//! Turning what the user typed or pasted into passwords worth trying.
//!
//! Home Assistant generates keys as 7 groups of 4 characters from `A-Z0-9` joined with
//! dashes (`XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX`) and stores them in the "emergency kit"
//! text file. Older backups use any password the user chose, so the input is always tried
//! as typed first and only then in normalised forms.

const GROUPS: usize = 7;
const GROUP_LEN: usize = 4;
const KEY_CHARS: usize = GROUPS * GROUP_LEN;
const KEY_LEN: usize = KEY_CHARS + GROUPS - 1;

/// Passwords to try, most literal first, without duplicates.
pub fn candidates(input: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if input.trim().is_empty() {
        return out;
    }
    let mut push = |value: String| {
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    };
    push(input.to_string());
    let trimmed = input.trim();
    push(trimmed.to_string());
    if let Some(key) = find_ha_key(input) {
        push(key);
    }
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    push(compact.clone());
    push(compact.to_uppercase());
    let alnum: String = compact.chars().filter(char::is_ascii_alphanumeric).collect();
    if alnum.len() == KEY_CHARS {
        push(group(&alnum.to_ascii_uppercase()));
    }
    out
}

fn group(chars: &str) -> String {
    chars
        .as_bytes()
        .chunks(GROUP_LEN)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect::<Vec<_>>()
        .join("-")
}

fn is_key_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

/// Finds a Home Assistant backup key anywhere in a text (an emergency kit, a pasted message).
///
/// Only a dash may not touch the key: pasting a multi-line emergency kit into a one-line field
/// drops the line breaks, gluing the key to the words around it ("…Encryption keyABCD-…-YZ12More…").
/// Seven groups of exactly four with dashes in between are specific enough on their own.
pub fn find_ha_key(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    if bytes.len() < KEY_LEN {
        return None;
    }
    (0..=bytes.len() - KEY_LEN).find_map(|start| {
        let window = &bytes[start..start + KEY_LEN];
        let shaped = window.iter().enumerate().all(|(index, byte)| {
            if index % (GROUP_LEN + 1) == GROUP_LEN { *byte == b'-' } else { is_key_char(*byte) }
        });
        let before_ok = start == 0 || bytes[start - 1] != b'-';
        let end = start + KEY_LEN;
        let after_ok = end == bytes.len() || bytes[end] != b'-';
        (shaped && before_ok && after_ok).then(|| String::from_utf8_lossy(window).to_ascii_uppercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AB12-CD34-EF56-GH78-IJ90-KL12-MN34";

    #[test]
    fn literal_first() {
        assert_eq!(candidates(" hunter2 ")[0], " hunter2 ");
        assert_eq!(candidates(" hunter2 ")[1], "hunter2");
    }

    #[test]
    fn regroups_ha_key() {
        assert!(candidates("ab12cd34ef56gh78ij90kl12mn34").contains(&KEY.to_string()));
        assert!(candidates("ab12 cd34 ef56 gh78 ij90 kl12 mn34").contains(&KEY.to_string()));
        assert!(candidates(&KEY.to_lowercase()).contains(&KEY.to_string()));
    }

    #[test]
    fn finds_key_in_emergency_kit() {
        let kit = format!("Home Assistant backup emergency kit\n\nEncryption key\n{KEY}\n\nMore info: https://example\n");
        assert_eq!(find_ha_key(&kit).as_deref(), Some(KEY));
        assert!(candidates(&kit).contains(&KEY.to_string()));
        assert_eq!(find_ha_key("AB12-CD34-EF56-GH78-IJ90-KL12-MN34-XY12"), None);
        assert_eq!(find_ha_key("no key here"), None);
        // A multi-line kit pasted into a one-line input loses its line breaks.
        let glued = kit.replace('\n', "");
        assert_eq!(find_ha_key(&glued).as_deref(), Some(KEY));
        assert!(candidates(&glued).contains(&KEY.to_string()));
    }
}
