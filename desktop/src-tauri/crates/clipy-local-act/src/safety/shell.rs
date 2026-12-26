//! Text that is plainly a command which does damage once a shell runs it. The
//! gate asks before typing it anywhere: a terminal does not always say that
//! it is one. It is a net for the plain spellings, not a shell parser.
//!
//! Portions derived from Skyfall (MIT, Copyright (c) 2026 Kamil Pyć),
//! <https://github.com/PycKamil/skyfall> at commit
//! 04da3e61e0dccfdb36538f21469e06a00a274afe:
//! `swift/Sources/SkyfallCore/Core/ShellAccess.swift`, rewritten in Rust, with
//! sudo only where a command begins and PowerShell's downloads added. See
//! NOTICE. The command line tool has the same in cli/src/act/shell.ts.

use super::*;

patterns_only! {
    CARRIED_ON = r"\\\n";
    BLANKS = r"[^\S\n]+";
    /// Where a command begins, and what may stand in front of it.
    SUDO = r#"(?:^|[\n;|&({`]|-c ["']|[\n;] ?(?:then|do|else) |xargs (?:-\S+ )*) ?(?:(?:env|command|exec|nohup|time|[a-z_][a-z0-9_]*=\S*) )*(?:[^\s;|&()]*/)?sudo ([^\s,.?!]+)"#;
    MKFS = r#"(?:^|[^\w-])mkfs(?:\.\w+)? +[-/$"'~]"#;
    DD = r"(?:^|[^\w-])dd (?:[a-z]+=\S* )*(?:if|of)=";
    SHELL_FUNCTION = r"([^\s(){};|&]{1,64}) ?\( ?\) ?\{([^}]{0,200})\}";
    /// `bash <(curl …)`, `sh -c "$(curl …)"`, `eval "$(wget …)"`,
    /// `iex (irm …)`.
    RUNS_INSIDE = &format!(
        r"(?:^|[\s;|&(/])(?:(?:{}|eval|source|\.) [^\n;|]{{0,200}}(?:<\(|\$\(|`)|(?:iex|invoke-expression) ?\() ?(?:\S*/)?(?:{})(?:$|[^\w-])",
        INTERPRETERS.join("|"),
        DOWNLOADS.join("|")
    );
    PIPE_AT_THE_END = r"\| ?\n\s*";
    OR_AND = r"\|\||&&";
}

/// "Sudo is ..." is a sentence.
const PROSE: &[&str] = &[
    "is",
    "was",
    "means",
    "meaning",
    "vs",
    "and",
    "or",
    "in",
    "on",
    "for",
    "without",
    "with",
    "to",
    "password",
    "access",
    "permission",
    "permissions",
    "rights",
    "commands",
    "tutorial",
];
/// What runs a program it is given on its input.
const INTERPRETERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "python",
    "python3",
    "perl",
    "ruby",
    "node",
    "osascript",
    "iex",
    "invoke-expression",
    "pwsh",
    "powershell",
];
const DOWNLOADS: &[&str] = &[
    "curl",
    "wget",
    "iwr",
    "irm",
    "invoke-webrequest",
    "invoke-restmethod",
];
const BEFORE_A_COMMAND: &[&str] = &["env", "command", "exec", "nohup", "sudo"];

/// "rm" for `/bin/rm`, `\rm` and `"rm`.
fn command_name(word: &str) -> &str {
    word.split(['/', '\\', '"', '\''])
        .rfind(|part| !part.is_empty())
        .unwrap_or("")
}

/// `rm` with both flags, however they are written: `-r -f`, `-Rfv`,
/// `--recursive --force`, before or after the path.
fn forces_removal(shell: &str) -> bool {
    let ends = [';', '|', '&', '\n', '(', ')', '`'];
    shell.split(ends).any(|command| {
        let mut words = command.split(' ').filter(|w| !w.is_empty());
        if !words.any(|w| matches!(command_name(w), "rm" | "remove-item")) {
            return false;
        }
        // After `--` everything is a path.
        let flags: Vec<&str> = words
            .take_while(|w| *w != "--")
            .filter(|w| w.starts_with('-'))
            .collect();
        let has = |letter: char, long: &str| {
            flags
                .iter()
                .any(|f| *f == long || (!f.starts_with("--") && f.contains(letter)))
        };
        has('r', "--recursive") && has('f', "--force")
    })
}

/// `:(){ :|:& };:` under any name.
fn is_fork_bomb(shell: &str) -> bool {
    SHELL_FUNCTION.captures_iter(shell).any(|c| {
        let body: String = c[2].chars().filter(|c| !c.is_whitespace()).collect();
        body.contains(&format!("{0}|{0}", &c[1]))
    })
}

/// A download that is run without being looked at.
fn runs_download(shell: &str) -> bool {
    if RUNS_INSIDE.is_match(shell) {
        return true;
    }
    // A pipe at the end of a line goes on in the next one.
    let joined = PIPE_AT_THE_END.replace_all(shell, "| ");
    let joined = OR_AND.replace_all(&joined, "\n");
    joined.split(['\n', ';']).any(|line| {
        let mut parts = line.split('|');
        let downloads = |part: &str| {
            part.split(' ')
                .any(|w| DOWNLOADS.contains(&command_name(w)))
        };
        parts.any(downloads)
            && parts.any(|part| {
                // "|& bash", "| env X=1 bash", "| /bin/bash"
                part.split([' ', '&', ')', '"', '\'', '`'])
                    .filter(|w| !w.is_empty())
                    .find(|w| !BEFORE_A_COMMAND.contains(w) && !w.contains('='))
                    .is_some_and(|w| INTERPRETERS.contains(&command_name(w)))
            })
    })
}

pub(super) fn is_dangerous(text: &str) -> bool {
    // One spelling: a continued line is one line, and any run of blanks is
    // one.
    let lines = text
        .to_lowercase()
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines = CARRIED_ON.replace_all(&lines, " ");
    let shell = BLANKS.replace_all(&lines, " ");
    SUDO.captures_iter(&shell).any(|c| !PROSE.contains(&&c[1]))
        || MKFS.is_match(&shell)
        || DD.is_match(&shell)
        || is_fork_bomb(&shell)
        || forces_removal(&shell)
        || runs_download(&shell)
}
