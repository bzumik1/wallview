const MAX_POINTS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Contact {
    Down { id: i32, x: f64, y: f64 },
    Motion { id: i32, x: f64, y: f64 },
    Up { id: i32 },
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub id: i32,
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Wake,
}

#[derive(Default)]
pub struct Touches {
    points: Vec<Point>,
    woke: bool,
}

impl Touches {
    pub fn handle(&mut self, contact: Contact, asleep: bool) -> Option<Action> {
        match contact {
            Contact::Down { id, x, y } => {
                if self.points.is_empty() {
                    self.woke = false;
                }
                self.place(Point { id, x, y });
                if asleep && !self.woke {
                    self.woke = true;
                    return Some(Action::Wake);
                }
            }
            Contact::Motion { id, x, y } => {
                if let Some(point) = self.points.iter_mut().find(|point| point.id == id) {
                    (point.x, point.y) = (x, y);
                }
            }
            Contact::Up { id } => self.points.retain(|point| point.id != id),
            Contact::Cancel => self.points.clear(),
        }
        None
    }

    pub fn held(&self) -> bool {
        !self.points.is_empty()
    }

    #[cfg(test)]
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    fn place(&mut self, point: Point) {
        if let Some(held) = self.points.iter_mut().find(|held| held.id == point.id) {
            *held = point;
        } else if self.points.len() < MAX_POINTS {
            self.points.push(point);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(id: i32) -> Contact {
        Contact::Down { id, x: 240.0, y: 240.0 }
    }

    #[test]
    fn a_touch_down_on_a_sleep_screen_wakes_once_per_sequence() {
        let mut touches = Touches::default();
        assert_eq!(touches.handle(down(1), true), Some(Action::Wake));
        assert_eq!(touches.handle(Contact::Motion { id: 1, x: 250.0, y: 260.0 }, true), None);
        assert_eq!(touches.handle(down(2), true), None);
        assert_eq!(touches.handle(Contact::Up { id: 1 }, true), None);
        assert_eq!(touches.handle(Contact::Up { id: 2 }, true), None);
        assert_eq!(touches.handle(down(3), true), Some(Action::Wake));
        assert_eq!(touches.handle(Contact::Cancel, true), None);
        assert_eq!(touches.handle(down(4), true), Some(Action::Wake));
    }

    #[test]
    fn touches_while_awake_never_wake() {
        let mut touches = Touches::default();
        assert!(!touches.held());
        assert_eq!(touches.handle(down(1), false), None);
        assert!(touches.held());
        assert_eq!(touches.handle(Contact::Up { id: 1 }, false), None);
        assert!(touches.points().is_empty());
        assert!(!touches.held());
    }

    #[test]
    fn a_finger_held_since_before_the_sleep_wakes_only_with_a_new_touch_down() {
        let mut touches = Touches::default();
        assert_eq!(touches.handle(down(1), false), None);
        assert_eq!(touches.handle(Contact::Motion { id: 1, x: 10.0, y: 10.0 }, true), None);
        assert_eq!(touches.handle(Contact::Up { id: 1 }, true), None);
        assert_eq!(touches.handle(down(1), false), None);
        assert_eq!(touches.handle(down(2), true), Some(Action::Wake));
        assert_eq!(touches.handle(down(3), true), None);
    }

    #[test]
    fn keeps_the_points_of_each_finger() {
        let mut touches = Touches::default();
        touches.handle(down(1), false);
        touches.handle(Contact::Down { id: 2, x: 10.0, y: 20.0 }, false);
        touches.handle(Contact::Motion { id: 1, x: 30.0, y: 40.0 }, false);
        touches.handle(Contact::Motion { id: 9, x: 0.0, y: 0.0 }, false);
        assert_eq!(touches.points(), &[Point { id: 1, x: 30.0, y: 40.0 }, Point { id: 2, x: 10.0, y: 20.0 }]);
        touches.handle(Contact::Up { id: 1 }, false);
        assert_eq!(touches.points(), &[Point { id: 2, x: 10.0, y: 20.0 }]);
        touches.handle(Contact::Cancel, false);
        assert!(touches.points().is_empty());
    }

    #[test]
    fn holds_a_bounded_number_of_points() {
        let mut touches = Touches::default();
        for id in 0..100 {
            touches.handle(down(id), false);
        }
        assert_eq!(touches.points().len(), MAX_POINTS);
        touches.handle(down(3), false);
        assert_eq!(touches.points().len(), MAX_POINTS);
    }
}
