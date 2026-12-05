//! Launch at login on Linux: an XDG autostart entry,
//! `$XDG_CONFIG_HOME/autostart/<identifier>.desktop` (the Desktop Application
//! Autostart Specification), which GNOME, KDE, Xfce, Cinnamon, MATE and LXQt
//! all start at login. Opt-in: nothing writes it until the user turns launch
//! at login on, and turning it off removes the file.

use std::fs;
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// What the session manager shows for the entry (GNOME's Startup
/// Applications, KDE's Autostart).
const NAME: &str = crate::edition::APP_NAME;

pub(super) fn is_enabled(entry: &Path) -> io::Result<bool> {
    let contents = match fs::read_to_string(entry) {
        Ok(contents) => contents,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };

    let keys = contents
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Desktop Entry]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.split_once('='));
    let mut has_command = false;
    for (key, value) in keys {
        match (key.trim(), value.trim()) {
            ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false") => return Ok(false),
            ("Exec", command) => has_command = !command.is_empty(),
            _ => {}
        }
    }
    Ok(has_command)
}

pub(super) fn enable(entry: &Path, executable: &Path) -> io::Result<()> {
    let command = exec_value(executable)?;
    let directory = entry.with_file_name("");
    fs::create_dir_all(&directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    write!(file, "{}", entry_contents(&command))?;
    // 0644 like every other desktop entry: it holds no secret, and some
    // session managers read autostart entries from a helper process. The
    // temporary file starts at 0600; the mode is set before it is renamed
    // into place, so the entry is never seen half-written or private.
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    file.as_file().sync_all()?;
    file.persist(entry).map_err(|error| error.error)?;
    Ok(())
}

/// The entry: never started in a terminal, and enabled explicitly for GNOME,
/// whose Startup Applications reads `X-GNOME-Autostart-enabled` as its
/// on/off switch (`is_enabled` honours a `false` the user set there).
fn entry_contents(command: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={NAME}\nComment=Start {NAME} when you log in\nExec={command}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

pub(super) fn disable(entry: &Path) -> io::Result<()> {
    match fs::remove_file(entry) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn exec_value(executable: &Path) -> io::Result<String> {
    let path = executable
        .to_str()
        .filter(|path| !path.contains('=') && !path.chars().any(char::is_control))
        .filter(|_| executable.is_absolute())
        .ok_or_else(|| {
            io::Error::new(
                ErrorKind::InvalidInput,
                "Use an absolute UTF-8 executable path without control characters or '='.",
            )
        })?;

    // GIO checks the program name before expanding %% in Exec. Put the app path
    // in an argument so paths containing a literal percent sign can start.
    let mut command = String::from("/usr/bin/env -- \"");
    // Desktop entries unescape string values before interpreting Exec quoting.
    for character in path.chars() {
        match character {
            '\\' => command.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                command.push_str(r"\\");
                command.push(character);
            }
            '%' => command.push_str("%%"),
            _ => command.push(character),
        }
    }
    command.push('"');
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_autostart_in_a_new_config_directory() {
        let config = tempfile::tempdir().unwrap();
        let entry = config.path().join("autostart/online.clipy.local.desktop");
        let executable = Path::new("/usr/bin/clipy-desktop");

        assert!(!is_enabled(&entry).unwrap());
        disable(&entry).unwrap();
        assert!(!entry.parent().unwrap().exists());
        enable(&entry, executable).unwrap();
        enable(&entry, executable).unwrap();
        assert!(is_enabled(&entry).unwrap());
        assert_eq!(
            fs::metadata(&entry).unwrap().permissions().mode() & 0o777,
            0o644
        );
        let contents = fs::read_to_string(&entry).unwrap();
        assert!(contents.starts_with("[Desktop Entry]\nType=Application\n"));
        assert!(contents.contains(&format!("\nName={NAME}\n")));
        assert!(contents.contains("\nExec=/usr/bin/env -- \"/usr/bin/clipy-desktop\"\n"));
        assert!(contents.contains("\nTerminal=false\n"));
        assert_eq!(fs::read_dir(entry.parent().unwrap()).unwrap().count(), 1);
        disable(&entry).unwrap();
        assert!(!is_enabled(&entry).unwrap());
    }

    #[test]
    fn respects_a_disabled_entry_and_can_enable_it_again() {
        let config = tempfile::tempdir().unwrap();
        let entry = config.path().join("online.clipy.local.desktop");
        let executable = Path::new("/usr/bin/clipy-desktop");

        for flag in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            fs::write(
                &entry,
                format!("[Desktop Entry]\nType=Application\nExec=/usr/bin/clipy-desktop\n{flag}\n"),
            )
            .unwrap();
            assert!(!is_enabled(&entry).unwrap());
            enable(&entry, executable).unwrap();
            assert!(is_enabled(&entry).unwrap());
        }
    }

    #[test]
    fn shell_metacharacters_are_escaped_in_the_exec_value() {
        let path = Path::new(r#"/tmp/Clipy $100% "Local" `AppImage`\.AppImage"#);
        assert_eq!(
            exec_value(path).unwrap(),
            r#"/usr/bin/env -- "/tmp/Clipy \\$100%% \\"Local\\" \\`AppImage\\`\\\\.AppImage""#
        );
    }

    #[test]
    fn an_invalid_executable_path_keeps_the_previous_entry() {
        let config = tempfile::tempdir().unwrap();
        let entry = config.path().join("online.clipy.local.desktop");
        enable(&entry, Path::new("/usr/bin/clipy-desktop")).unwrap();
        let original = fs::read(&entry).unwrap();

        let error = enable(&entry, Path::new("/tmp/Clipy\nHidden=true.AppImage")).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(fs::read(entry).unwrap(), original);
    }
}
