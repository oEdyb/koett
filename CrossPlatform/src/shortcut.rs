use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Space,
    Letter(char),
    Number(u8),
    Function(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shortcut {
    pub modifiers: Modifiers,
    pub key: Key,
}

impl Shortcut {
    pub fn new(modifiers: Modifiers, key: Key) -> Result<Self, String> {
        if !modifiers.control && !modifiers.alt && !modifiers.shift && !modifiers.super_key {
            return Err("a shortcut needs at least one modifier".to_string());
        }
        if key == Key::Function(12) {
            return Err("F12 is reserved by Windows and cannot be used".to_string());
        }
        Ok(Self { modifiers, key })
    }

    #[cfg(target_os = "linux")]
    pub fn to_global_hotkey(&self) -> Result<global_hotkey::hotkey::HotKey, String> {
        use global_hotkey::hotkey::{Code, HotKey, Modifiers as HotKeyModifiers};

        let mut modifiers = HotKeyModifiers::empty();
        modifiers.set(HotKeyModifiers::CONTROL, self.modifiers.control);
        modifiers.set(HotKeyModifiers::ALT, self.modifiers.alt);
        modifiers.set(HotKeyModifiers::SHIFT, self.modifiers.shift);
        modifiers.set(HotKeyModifiers::SUPER, self.modifiers.super_key);

        let key = match self.key {
            Key::Space => Code::Space,
            Key::Letter('A') => Code::KeyA,
            Key::Letter('B') => Code::KeyB,
            Key::Letter('C') => Code::KeyC,
            Key::Letter('D') => Code::KeyD,
            Key::Letter('E') => Code::KeyE,
            Key::Letter('F') => Code::KeyF,
            Key::Letter('G') => Code::KeyG,
            Key::Letter('H') => Code::KeyH,
            Key::Letter('I') => Code::KeyI,
            Key::Letter('J') => Code::KeyJ,
            Key::Letter('K') => Code::KeyK,
            Key::Letter('L') => Code::KeyL,
            Key::Letter('M') => Code::KeyM,
            Key::Letter('N') => Code::KeyN,
            Key::Letter('O') => Code::KeyO,
            Key::Letter('P') => Code::KeyP,
            Key::Letter('Q') => Code::KeyQ,
            Key::Letter('R') => Code::KeyR,
            Key::Letter('S') => Code::KeyS,
            Key::Letter('T') => Code::KeyT,
            Key::Letter('U') => Code::KeyU,
            Key::Letter('V') => Code::KeyV,
            Key::Letter('W') => Code::KeyW,
            Key::Letter('X') => Code::KeyX,
            Key::Letter('Y') => Code::KeyY,
            Key::Letter('Z') => Code::KeyZ,
            Key::Number(0) => Code::Digit0,
            Key::Number(1) => Code::Digit1,
            Key::Number(2) => Code::Digit2,
            Key::Number(3) => Code::Digit3,
            Key::Number(4) => Code::Digit4,
            Key::Number(5) => Code::Digit5,
            Key::Number(6) => Code::Digit6,
            Key::Number(7) => Code::Digit7,
            Key::Number(8) => Code::Digit8,
            Key::Number(9) => Code::Digit9,
            Key::Function(1) => Code::F1,
            Key::Function(2) => Code::F2,
            Key::Function(3) => Code::F3,
            Key::Function(4) => Code::F4,
            Key::Function(5) => Code::F5,
            Key::Function(6) => Code::F6,
            Key::Function(7) => Code::F7,
            Key::Function(8) => Code::F8,
            Key::Function(9) => Code::F9,
            Key::Function(10) => Code::F10,
            Key::Function(11) => Code::F11,
            Key::Function(12) => Code::F12,
            Key::Function(13) => Code::F13,
            Key::Function(14) => Code::F14,
            Key::Function(15) => Code::F15,
            Key::Function(16) => Code::F16,
            Key::Function(17) => Code::F17,
            Key::Function(18) => Code::F18,
            Key::Function(19) => Code::F19,
            Key::Function(20) => Code::F20,
            Key::Function(21) => Code::F21,
            Key::Function(22) => Code::F22,
            Key::Function(23) => Code::F23,
            Key::Function(24) => Code::F24,
            key => return Err(format!("unsupported shortcut key: {key:?}")),
        };
        Ok(HotKey::new(Some(modifiers), key))
    }

    pub fn portal_trigger(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers.control {
            parts.push("CTRL".to_string());
        }
        if self.modifiers.alt {
            parts.push("ALT".to_string());
        }
        if self.modifiers.shift {
            parts.push("SHIFT".to_string());
        }
        if self.modifiers.super_key {
            parts.push("LOGO".to_string());
        }
        parts.push(match self.key {
            Key::Space => "space".to_string(),
            Key::Letter(letter) => letter.to_ascii_lowercase().to_string(),
            Key::Number(number) => number.to_string(),
            Key::Function(number) => format!("F{number}"),
        });
        parts.join("+")
    }
}

impl FromStr for Shortcut {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let mut modifiers = Modifiers::default();
        let mut key = None;
        for part in value
            .split('+')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers.control = true,
                "alt" | "option" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                "super" | "win" | "meta" => modifiers.super_key = true,
                name if key.is_none() => key = Some(parse_key(name)?),
                _ => return Err(format!("shortcut has more than one key: {value}")),
            }
        }
        Shortcut::new(
            modifiers,
            key.ok_or_else(|| "shortcut is missing its key".to_string())?,
        )
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.modifiers.control {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers.alt {
            parts.push("Alt".to_string());
        }
        if self.modifiers.shift {
            parts.push("Shift".to_string());
        }
        if self.modifiers.super_key {
            parts.push("Super".to_string());
        }
        parts.push(match self.key {
            Key::Space => "Space".to_string(),
            Key::Letter(letter) => letter.to_ascii_uppercase().to_string(),
            Key::Number(number) => number.to_string(),
            Key::Function(number) => format!("F{number}"),
        });
        write!(output, "{}", parts.join("+"))
    }
}

fn parse_key(name: &str) -> Result<Key, String> {
    if name == "space" {
        return Ok(Key::Space);
    }
    if let Some(number) = name.strip_prefix('f').and_then(|value| value.parse().ok())
        && (1..=24).contains(&number)
    {
        return Ok(Key::Function(number));
    }
    if name.len() == 1 {
        let character = name.chars().next().expect("one-byte key has one character");
        if character.is_ascii_alphabetic() {
            return Ok(Key::Letter(character.to_ascii_uppercase()));
        }
        if let Some(number) = character.to_digit(10) {
            return Ok(Key::Number(number as u8));
        }
    }
    Err(format!("unsupported shortcut key: {name}"))
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::{Key, Shortcut};

    #[test]
    fn default_shortcut_round_trips() {
        let shortcut = Shortcut::from_str("Ctrl+Shift+Space").unwrap();
        assert_eq!(shortcut.key, Key::Space);
        assert_eq!(shortcut.to_string(), "Ctrl+Shift+Space");
    }

    #[test]
    fn shortcut_needs_a_modifier() {
        assert!(Shortcut::from_str("Space").is_err());
    }

    #[test]
    fn shortcut_rejects_windows_reserved_f12() {
        assert!(Shortcut::from_str("Ctrl+F12").is_err());
    }

    #[test]
    fn shortcut_accepts_cross_platform_modifier_names() {
        assert_eq!(
            Shortcut::from_str("Win+Alt+K").unwrap().to_string(),
            "Alt+Super+K"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn shortcut_builds_a_global_hotkey_from_typed_keys() {
        use global_hotkey::hotkey::{Code, HotKey, Modifiers};

        for (binding, modifiers, key) in [
            ("Meta+K", Modifiers::SUPER, Code::KeyK),
            ("Win+Alt+K", Modifiers::SUPER | Modifiers::ALT, Code::KeyK),
            (
                "Ctrl+Shift+Space",
                Modifiers::CONTROL | Modifiers::SHIFT,
                Code::Space,
            ),
            ("Alt+F4", Modifiers::ALT, Code::F4),
            ("Ctrl+0", Modifiers::CONTROL, Code::Digit0),
        ] {
            let shortcut = Shortcut::from_str(binding).expect(binding);
            assert_eq!(
                shortcut.to_global_hotkey(),
                Ok(HotKey::new(Some(modifiers), key))
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn global_hotkey_rejects_out_of_range_keys() {
        let mut shortcut = Shortcut::from_str("Ctrl+A").expect("valid shortcut");
        for key in [Key::Letter('é'), Key::Number(10), Key::Function(25)] {
            shortcut.key = key;
            assert!(shortcut.to_global_hotkey().is_err());
        }
    }

    #[test]
    fn shortcut_builds_an_xdg_preferred_trigger() {
        assert_eq!(
            Shortcut::from_str("Ctrl+Shift+Space")
                .unwrap()
                .portal_trigger(),
            "CTRL+SHIFT+space"
        );
    }
}
