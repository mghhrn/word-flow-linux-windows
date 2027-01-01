//! How apps are told apart in the settings.

/// Parts of Windows that ask for passwords or stand for the locked screen.
const SYSTEM_PROMPTS: [&str; 5] =
    ["consent.exe", "credentialuibroker.exe", "logonui.exe", "lockapp.exe", "credwiz.exe"];

pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// The identity of an ordinary program: its path in lower case. Some apps live in a folder named after their version and
/// move with every update (`app-1.0.9163`), so that part becomes a star.
pub fn identity(path: &str) -> String {
    let parts: Vec<String> = path
        .to_lowercase()
        .split('\\')
        .map(|part| {
            let number = part.strip_prefix("app-").or_else(|| part.strip_prefix('v')).unwrap_or(part);
            let is_version = number.contains('.')
                && number.split('.').all(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()));
            if is_version { "*".into() } else { part.into() }
        })
        .collect();
    parts.join("\\")
}

pub fn is_system_prompt(path: &str) -> bool {
    SYSTEM_PROMPTS.contains(&file_name(path).to_lowercase().as_str())
}

/// For the report: never the folders, which can hold the name of the user.
pub fn short(identity: &str) -> &str {
    if identity.contains('!') { identity } else { file_name(identity) }
}

/// A name to show: `c:\…\code.exe` is "Code", and `Microsoft.WindowsNotepad_8wekyb3d8bbwe!App` is "WindowsNotepad".
pub fn title(identity: &str) -> String {
    let name = match identity.split_once('!') {
        Some((package, _)) => {
            let package = package.split('_').next().unwrap_or(package);
            package.rsplit('.').next().unwrap_or(package)
        }
        None => file_name(identity).trim_end_matches(".exe"),
    };
    let mut letters = name.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_does_not_change_the_identity() {
        let one = identity(r"C:\Users\Anna\AppData\Local\Discord\app-1.0.9163\Discord.exe");
        assert_eq!(one, r"c:\users\anna\appdata\local\discord\*\discord.exe");
        assert_eq!(one, identity(r"C:\Users\Anna\AppData\Local\Discord\app-1.0.10000\Discord.exe"));
        assert_eq!(identity(r"C:\Program Files\7-Zip\7zFM.exe"), r"c:\program files\7-zip\7zfm.exe");
        assert_eq!(identity(r"C:\Tools\v2.31\x.exe"), r"c:\tools\*\x.exe");
    }

    #[test]
    fn password_prompts_of_the_system_are_known() {
        assert!(is_system_prompt(r"C:\Windows\System32\consent.exe"));
        assert!(is_system_prompt(r"C:\Windows\System32\CredentialUIBroker.exe"));
        assert!(!is_system_prompt(r"C:\Windows\System32\notepad.exe"));
    }

    #[test]
    fn the_report_shows_no_folders() {
        assert_eq!(short(r"c:\users\anna\apps\slack.exe"), "slack.exe");
        assert_eq!(short("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"), "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App");
    }

    #[test]
    fn apps_have_a_readable_name() {
        assert_eq!(title(r"c:\users\*\code.exe"), "Code");
        assert_eq!(title("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"), "WindowsNotepad");
        assert_eq!(title(""), "");
    }
}
