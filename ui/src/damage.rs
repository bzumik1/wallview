use crate::voice_render::{Area, SIDE};

pub const BAND: usize = 16;

pub struct Damage(pub [Area; SIDE / BAND]);

impl Damage {
    pub fn empty() -> Self {
        Self([Area::EMPTY; SIDE / BAND])
    }

    pub fn areas(&self) -> impl Iterator<Item = Area> + '_ {
        self.0.iter().copied().filter(|a| !a.is_empty())
    }
}

impl From<Area> for Damage {
    fn from(area: Area) -> Self {
        let mut damage = Self::empty();
        damage.0[0] = area;
        damage
    }
}

impl From<(i32, i32, i32, i32)> for Damage {
    fn from((x, y, w, h): (i32, i32, i32, i32)) -> Self {
        Area::around(x, y, w, h).into()
    }
}
