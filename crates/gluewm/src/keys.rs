//! Parsing of key binding specs such as "Super+Shift+Left".

use xkbcommon::xkb;

// river_seat_v1.modifiers
pub const MOD_SHIFT: u32 = 1;

pub const MOD_CTRL: u32 = 4;
pub const MOD_ALT: u32 = 8;
pub const MOD_SUPER: u32 = 64;

pub fn parse_modifier(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().as_str() {
        "super" | "win" | "logo" | "mod4" | "meta" => Some(MOD_SUPER),
        "alt" | "mod1" => Some(MOD_ALT),
        "ctrl" | "control" => Some(MOD_CTRL),
        "shift" => Some(MOD_SHIFT),
        _ => None,
    }
}

/// A parsed binding: modifier mask plus every keysym that should trigger it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySpec {
    pub modifiers: u32,
    pub keysyms: Vec<u32>,
}

/// Keypad digits produce different keysyms depending on NumLock. A binding
/// on KP_<digit> registers both so it works in either state.
fn keypad_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "KP_0" => "KP_Insert",
        "KP_1" => "KP_End",
        "KP_2" => "KP_Down",
        "KP_3" => "KP_Next",
        "KP_4" => "KP_Left",
        "KP_5" => "KP_Begin",
        "KP_6" => "KP_Right",
        "KP_7" => "KP_Home",
        "KP_8" => "KP_Up",
        "KP_9" => "KP_Prior",
        _ => return None,
    })
}

fn keysym(name: &str) -> Option<u32> {
    let exact = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);

    let sym = if exact.raw() != 0 {
        exact
    } else {
        xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE)
    };

    (sym.raw() != 0).then(|| sym.raw())
}

pub fn parse(spec: &str) -> Result<KeySpec, String> {
    let mut parts: Vec<&str> = spec.split('+').map(str::trim).collect();

    // "Super++" style specs are not supported; the plus key is named "plus".
    let key = parts
        .pop()
        .filter(|k| !k.is_empty())
        .ok_or("missing key name")?;

    let mut modifiers = 0;

    for m in parts {
        modifiers |= parse_modifier(m).ok_or_else(|| format!("unknown modifier '{m}'"))?;
    }

    // Single letters are matched on their unshifted keysym.
    let lowered;

    let key = if key.chars().count() == 1 && key.chars().all(char::is_alphabetic) {
        lowered = key.to_lowercase();
        lowered.as_str()
    } else {
        key
    };

    let mut keysyms = vec![keysym(key).ok_or_else(|| format!("unknown key '{key}'"))?];

    if let Some(alias) = keypad_alias(key) {
        if let Some(sym) = keysym(alias) {
            keysyms.push(sym);
        }
    }

    Ok(KeySpec { modifiers, keysyms })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs() {
        let k = parse("Super+Shift+Left").unwrap();
        assert_eq!(k.modifiers, MOD_SUPER | MOD_SHIFT);
        assert_eq!(k.keysyms, vec![0xff51]);
        assert_eq!(parse("Super+Q").unwrap().keysyms, vec![0x71]);
        assert_eq!(parse("Super+KP_5").unwrap().keysyms, vec![0xffb5, 0xff9d]);
        assert_eq!(parse("XF86AudioMute").unwrap().modifiers, 0);
        assert_eq!(parse("Ctrl+Shift+Print").unwrap().keysyms, vec![0xff61]);
        assert!(parse("Hyper+x").is_err());
        assert!(parse("Super+NoSuchKey").is_err());
        assert!(parse("Super+").is_err());
    }
}
