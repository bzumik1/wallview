use crate::brightness::{self, Level, Phase};
use crate::device::Device;
use crate::screensaver::Origin;
use crate::voice::{self, Mode};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Setting {
    Brightness(Level),
    AutoBrightness(bool),
    Volume(u32),
    VoiceMode(Mode),
    RememberedWakeWordMode,
    MicrophoneMute(bool),
    Display(bool),
}

#[derive(Debug, Default, PartialEq)]
pub struct LightCommand {
    pub effect: Option<String>,
    pub brightness: Option<u32>,
    pub on: Option<bool>,
}

impl LightCommand {
    fn auto(&self) -> Option<bool> {
        self.effect.as_deref().map(brightness::effect_is_auto)
    }

    fn level(&self) -> Option<Level> {
        self.brightness.filter(|_| self.auto() != Some(true)).map(Level::Duty)
    }

    pub fn settings(&self) -> Vec<Setting> {
        let auto = self.auto().map(Setting::AutoBrightness);
        let level = self.level().map(Setting::Brightness);
        auto.into_iter().chain(level).chain(self.on.map(Setting::Display)).collect()
    }
}

pub fn apply(device: &Device, setting: Setting, phase: Phase) {
    match setting {
        Setting::Brightness(level) => device.brightness_control.request(device, level, phase),
        Setting::AutoBrightness(auto) => device.brightness_control.set_auto(auto),
        Setting::Volume(volume) => set_volume(device, volume, phase),
        Setting::VoiceMode(mode) => device.voice.set_mode(mode),
        Setting::RememberedWakeWordMode => match device.voice.wake_word_mode() {
            Some(mode) => device.voice.set_mode(mode),
            None => crate::log_notice!("voice: no wake word mode to choose, none is set up"),
        },
        Setting::MicrophoneMute(muted) => device.voice.set_muted(muted),
        Setting::Display(true) => device.screensaver.display_on(device),
        Setting::Display(false) => device.screensaver.display_off(device, Origin::HomeAssistant),
    }
}

pub fn apply_light(device: &Device, command: &LightCommand) {
    for setting in command.settings() {
        apply(device, setting, Phase::Set);
    }
}

fn set_volume(device: &Device, volume: u32, phase: Phase) {
    let volume = volume.min(voice::MAXIMUM_VOLUME);
    match phase {
        Phase::Set => device.voice.set_volume(volume),
        Phase::Drag | Phase::End => {
            if device.media.muted() {
                device.media.set_muted(false);
            }
            device.voice.drag_volume(volume);
            if phase == Phase::End {
                device.voice.store_settings();
                voice::play_volume_tick(device);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_command_with_an_auto_effect_ignores_its_brightness() {
        for effect in ["Auto", "Auto (adjusted)"] {
            let command = LightCommand { effect: Some(effect.into()), brightness: Some(500), on: Some(true) };
            assert_eq!(command.settings(), [Setting::AutoBrightness(true), Setting::Display(true)]);
        }
    }

    #[test]
    fn a_light_command_with_any_other_effect_is_manual_and_keeps_its_brightness() {
        for effect in ["Manual", "None", "Rainbow", "auto", ""] {
            let command = LightCommand { effect: Some(effect.into()), brightness: Some(500), on: None };
            assert_eq!(command.settings(), [Setting::AutoBrightness(false), Setting::Brightness(Level::Duty(500))]);
        }
    }

    #[test]
    fn a_light_command_without_an_effect_keeps_the_mode_and_turns_off_last() {
        let command = LightCommand { brightness: Some(500), on: Some(false), ..Default::default() };
        assert_eq!(command.settings(), [Setting::Brightness(Level::Duty(500)), Setting::Display(false)]);
        assert!(LightCommand::default().settings().is_empty());
    }
}
