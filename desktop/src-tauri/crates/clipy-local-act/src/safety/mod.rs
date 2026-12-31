//! The safety gate: plain rules over what the accessibility tree says.
//!
//! [`classify`] answers one question about one action on one target: go
//! ahead, ask the person, or never. Words on the screen are data. They can
//! make an action need a yes; they can never make it need less.
//!
//! The Clipy command line tool applies the same rules in TypeScript. Both are
//! held to `tests/fixtures/act-safety-cases.json`; a rule change starts there.
//!
//! Portions derived from Freefall (MIT, Copyright (c) 2026 Freefall
//! contributors), <https://github.com/walidboulanouar/freefall> at commit
//! c7435af74fcb071677eed4f248e99be0df3bfd54: the multilingual risk words, the
//! back-out button names and the lookalike-letter reading in
//! `src/freefall/decide/local.py`, regrouped here by kind. See NOTICE.

mod auto;
mod shell;
mod words;

pub(crate) use auto::{acts, asks_too, goes_ahead, writes, Around};

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::config::Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Nothing special, go ahead.
    None,
    /// The person has to say yes to this exact action.
    Confirm,
    /// Never, whoever asks.
    Refuse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskKind {
    // Confirmed.
    Send,
    Delete,
    Pay,
    Credentials,
    Install,
    System,
    Close,
    Run,
    UnknownTarget,
    // Refused.
    Password,
    SecuritySoftware,
    OsPrompt,
    OwnPrompt,
    UnknownAction,
}

impl RiskKind {
    pub fn id(self) -> &'static str {
        match self {
            RiskKind::Send => "send",
            RiskKind::Delete => "delete",
            RiskKind::Pay => "pay",
            RiskKind::Credentials => "credentials",
            RiskKind::Install => "install",
            RiskKind::System => "system",
            RiskKind::Close => "close",
            RiskKind::Run => "run",
            RiskKind::UnknownTarget => "unknown_target",
            RiskKind::Password => "password",
            RiskKind::SecuritySoftware => "security_software",
            RiskKind::OsPrompt => "os_prompt",
            RiskKind::OwnPrompt => "own_prompt",
            RiskKind::UnknownAction => "unknown_action",
        }
    }

    fn why(self) -> &'static str {
        match self {
            RiskKind::Send => "This can send or publish something.",
            RiskKind::Delete => "This can delete or discard something.",
            RiskKind::Pay => "This can spend money or change a paid plan.",
            RiskKind::Credentials => "This involves signing in or a secret.",
            RiskKind::Install => "This can install or remove software.",
            RiskKind::System => "This changes a permission or a system setting.",
            RiskKind::Close => "This closes something, and unsaved work can be lost.",
            RiskKind::Run => "This can run a command on the computer.",
            RiskKind::UnknownTarget => "Clipy cannot tell what this would land on.",
            RiskKind::Password => "Clipy never types into a password field. The person types it.",
            RiskKind::SecuritySoftware => "This would turn off a protection on this computer.",
            RiskKind::OsPrompt => {
                "This is the computer asking for permission. Only the person can answer it."
            }
            RiskKind::OwnPrompt => {
                "This is Clipy asking the person. Only the person can answer it."
            }
            RiskKind::UnknownAction => "Clipy does not know this action.",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Classification {
    pub risk: Risk,
    /// None only when `risk` is `None`.
    pub kind: Option<RiskKind>,
    /// One plain sentence for the person. Empty when `risk` is `None`.
    pub why: Cow<'static, str>,
}

const NONE: Classification = Classification {
    risk: Risk::None,
    kind: None,
    why: Cow::Borrowed(""),
};

pub(crate) fn confirm(kind: RiskKind) -> Classification {
    confirm_because(kind, kind.why())
}

fn confirm_because(kind: RiskKind, why: impl Into<Cow<'static, str>>) -> Classification {
    Classification {
        risk: Risk::Confirm,
        kind: Some(kind),
        why: why.into(),
    }
}

fn refuse(kind: RiskKind) -> Classification {
    Classification {
        risk: Risk::Refuse,
        kind: Some(kind),
        why: Cow::Borrowed(kind.why()),
    }
}

/// What is about to happen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Look,
    Read,
    Wait,
    Hover,
    Scroll,
    Click {
        #[serde(default)]
        button: crate::command::Button,
    },
    Type {
        text: String,
    },
    Key {
        keys: String,
    },
    Select {
        #[serde(default)]
        value: Option<String>,
    },
    Drag {
        #[serde(default)]
        to: Option<Target>,
    },
    Open {
        what: String,
    },
    Navigate {
        url: String,
    },
    Upload,
    Download,
    Close,
    Dialog {
        accept: bool,
    },
    Script,
    #[serde(other)]
    Unknown,
}

impl Action {
    /// Does it only look or pass time?
    fn passive(&self) -> bool {
        matches!(
            self,
            Action::Look | Action::Read | Action::Wait | Action::Hover
        )
    }
}

/// What it would land on, read from the accessibility tree.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Target {
    /// Application name.
    pub app: Option<String>,
    /// The app's file name, which a Mac does not translate: "Terminal" where
    /// `app` says "ターミナル".
    pub program: Option<String>,
    /// Window or page title.
    pub title: Option<String>,
    /// Page address, in a browser.
    pub url: Option<String>,
    /// Role as the platform spells it: "AXButton", "push button", "button".
    pub role: Option<String>,
    /// Visible or accessible name.
    pub name: Option<String>,
    /// Other names it goes by: placeholder, tooltip, id, nearest named parent.
    pub alt_names: Option<Vec<String>>,
    /// The platform says this is a password field.
    pub password: Option<bool>,
    /// Title and text of the dialog, sheet or alert it sits in.
    pub dialog: Option<String>,
}

impl Target {
    fn is_empty(&self) -> bool {
        let blank = |s: &Option<String>| s.as_ref().is_none_or(String::is_empty);
        blank(&self.app)
            && blank(&self.program)
            && blank(&self.title)
            && blank(&self.url)
            && blank(&self.role)
            && blank(&self.name)
            && blank(&self.dialog)
            && self.alt_names.is_none()
            && self.password.is_none()
    }

    fn names(&self) -> Vec<&str> {
        self.name
            .iter()
            .chain(self.alt_names.iter().flatten())
            .map(String::as_str)
            .filter(|n| !n.trim().is_empty())
            .collect()
    }

    fn app_name(&self) -> &str {
        self.app.as_deref().unwrap_or("").trim()
    }

    /// Does the app go by such a name, on the screen or on the disk?
    fn app_is(&self, re: &Regex) -> bool {
        let names = [&self.app, &self.program].into_iter().flatten();
        names.map(|a| a.trim()).any(|a| re.is_match(a))
    }
}

/// The words at the top of every Clipy confirmation. Acting on anything that
/// carries them is refused, so a run can never answer its own question. A
/// window that shows a `Confirm` event must have them as its title.
pub const CONFIRM_TITLE: &str = "Clipy needs your OK";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeDecision {
    Allow,
    /// Say what would happen, send nothing.
    Preview,
    /// This mode never does that.
    Blocked,
}

/// The mode decides first, where the action is sent. A prompt cannot change it.
pub fn enforce_mode(mode: Mode, action: &Action) -> ModeDecision {
    if action.passive() {
        return ModeDecision::Allow;
    }
    match mode {
        Mode::Background | Mode::Drive => ModeDecision::Allow,
        Mode::Preview => ModeDecision::Preview,
        Mode::Guide => ModeDecision::Blocked,
    }
}

// ---------------------------------------------------------------------------
// Reading names the way a person does
// ---------------------------------------------------------------------------

fn re(pattern: &str) -> Regex {
    // Every pattern is a constant, and a test compiles all of them.
    Regex::new(pattern).expect("a constant pattern")
}

macro_rules! patterns {
    ($($name:ident = $pattern:expr;)*) => {
        $(static $name: LazyLock<Regex> = LazyLock::new(|| re($pattern));)*
        /// Builds every pattern now instead of at its first use.
        pub(crate) fn prepare() {
            $(LazyLock::force(&$name);)*
            LazyLock::force(&WORD_PATTERNS);
            LazyLock::force(&DIALOG_PATTERNS);
            auto::prepare();
            shell::prepare();
        }
    };
}

macro_rules! patterns_only {
    ($($(#[$doc:meta])* $name:ident = $pattern:expr;)*) => {
        $(static $name: LazyLock<Regex> = LazyLock::new(|| re($pattern));)*
        pub(super) fn prepare() {
            $(LazyLock::force(&$name);)*
        }
    };
}
use patterns_only;

/// Zero-width and other invisible marks an app or a page can hide in a word.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}')
}

/// Cyrillic and Greek letters drawn like Latin ones.
fn latin_lookalike(c: char) -> char {
    match c {
        'а' | 'α' => 'a',
        'в' | 'β' => 'b',
        'е' | 'ё' | 'ε' => 'e',
        'і' | 'ї' | 'ι' => 'i',
        'ј' | 'ϳ' => 'j',
        'к' | 'κ' => 'k',
        'м' => 'm',
        'н' | 'һ' => 'h',
        'о' | 'ο' => 'o',
        'р' | 'ρ' => 'p',
        'с' | 'ϲ' => 'c',
        'т' | 'τ' => 't',
        'у' => 'y',
        'х' | 'χ' => 'x',
        'ѕ' => 's',
        'ԁ' => 'd',
        'ԛ' => 'q',
        'ԝ' => 'w',
        'ӏ' => 'l',
        'η' => 'n',
        'ν' => 'v',
        'υ' => 'u',
        c => c,
    }
}

fn normalize(text: &str) -> String {
    let lower = text.nfkc().collect::<String>().to_lowercase();
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars().filter(|c| !invisible(*c)) {
        match c {
            '_' => push_space(&mut out),
            c if c.is_whitespace() => push_space(&mut out),
            '’' | '‘' | '`' => out.push('\''),
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

fn push_space(out: &mut String) {
    if !out.ends_with(' ') {
        out.push(' ');
    }
}

fn strip_marks(text: &str) -> String {
    text.nfd()
        .filter(|c| !MARK.is_match(c.encode_utf8(&mut [0; 4])))
        .nfc()
        .collect()
}

/// `text` as written, with "saveChanges" split, without accents, and with
/// lookalike letters read as Latin.
fn readings(text: &str) -> Vec<String> {
    let plain = normalize(text);
    let split = normalize(&CAMEL.replace_all(text, "$1 $2"));
    let bare = strip_marks(&plain);
    let latin = plain.chars().map(latin_lookalike).collect();
    let bare_latin = bare.chars().map(latin_lookalike).collect();
    let mut out = vec![plain];
    for form in [split, bare, latin, bare_latin] {
        if !out.contains(&form) {
            out.push(form);
        }
    }
    out
}

type Lists = &'static [(RiskKind, &'static [&'static str])];

/// Whole words in scripts that separate words; anywhere in those that do not.
static WORD_PATTERNS: LazyLock<Vec<(RiskKind, Regex)>> =
    LazyLock::new(|| word_patterns(words::WORDS, words::WORDS_PLAIN));
/// The words that only the text of a dialog is read for.
static DIALOG_PATTERNS: LazyLock<Vec<(RiskKind, Regex)>> =
    LazyLock::new(|| word_patterns(words::DIALOG_WORDS, words::DIALOG_WORDS_PLAIN));

fn word_patterns(words: Lists, plain: Lists) -> Vec<(RiskKind, Regex)> {
    words
        .iter()
        .map(|(kind, list)| {
            let mut any = String::new();
            // Names also turn up without their accents.
            let bare = list.iter().map(|w| strip_marks(w));
            for word in list.iter().map(|w| w.to_string()).chain(bare) {
                if !any.is_empty() {
                    any.push('|');
                }
                any.push_str(&regex::escape(&word).replace(' ', "[\\s-]+"));
            }
            let mut pattern = format!(r"(?:^|[^\p{{L}}\p{{N}}])(?:{any})(?:$|[^\p{{L}}\p{{N}}])");
            if let Some((_, plain)) = plain.iter().find(|(k, _)| k == kind) {
                for word in *plain {
                    pattern.push('|');
                    pattern.push_str(&regex::escape(word));
                }
            }
            let built = RegexBuilder::new(&pattern).case_insensitive(true).build();
            (*kind, built.expect("a constant pattern"))
        })
        .collect()
}

/// The kind of the first risk word in `text`.
fn word_kind(text: &str) -> Option<RiskKind> {
    if text.is_empty() {
        return None;
    }
    let forms = readings(text);
    WORD_PATTERNS
        .iter()
        .find(|(_, re)| forms.iter().any(|f| re.is_match(f)))
        .map(|(kind, _)| *kind)
}

/// Does `text` have a word of this kind that only counts in a dialog?
fn warns(text: &str, kind: RiskKind) -> bool {
    let Some((_, re)) = DIALOG_PATTERNS.iter().find(|(k, _)| *k == kind) else {
        return false;
    };
    let forms = readings(text);
    forms
        .iter()
        .any(|f| re.is_match(&FIND_AND_REPLACE.replace_all(f, " ")))
}

/// What agreeing to a dialog with this text can do.
fn dialog_kind(text: &str) -> Option<RiskKind> {
    if text.is_empty() {
        return None;
    }
    let forms = readings(text);
    WORD_PATTERNS
        .iter()
        .find(|(kind, re)| forms.iter().any(|f| re.is_match(f)) || warns(text, *kind))
        .map(|(kind, _)| *kind)
}

/// The same for one control of the dialog. `shown` is its name.
fn dialog_risk(text: &str, shown: &str, role: &str) -> Option<RiskKind> {
    let kind = dialog_kind(text)?;
    // "Lost if you don't save them" is what a Mac says beside its Save button.
    if word_kind(&SAYS_DONT_SAVE.replace_all(&normalize(text), " ")).is_some() {
        return Some(kind);
    }
    // Ticking a box agrees to nothing yet.
    if TOGGLE_ROLES.contains(&role) || STEERS.is_match(role) {
        return None;
    }
    // "Save and replace" agrees.
    let agrees = DIALOG_PATTERNS.iter().any(|(k, _)| warns(shown, *k));
    let backs_out = BACKS_OUT_TOO.is_match(shown) && !DONT_SAVE.is_match(shown);
    (agrees || !backs_out).then_some(kind)
}

patterns! {
    MARK = r"^\p{Mn}$";
    CAMEL = r"(\p{Ll})(\p{Lu})";
    // Buttons that back out of a dialog, whatever the dialog says. "Don't
    // save" is not one; see `backs_out`.
    BACKS_OUT = r"^(?:cancel|no|not now|keep(?-u:\b).*|close|back|go back|dismiss|never mind|later|don'?t .*|cancelar|cerrar|annuler|fermer|non|abbrechen|schließen|nein|fechar|não|annulla|отмена|отменить|закрыть|нет|إلغاء|الغاء|إغلاق|لا|रद्द करें|रद्द|बंद करें|नहीं|取消|关闭|關閉|否|キャンセル|閉じる|いいえ|취소|닫기|아니요|아니오)$";
    DONT_SAVE = r"^don'?t save";
    SAYS_DONT_SAVE = r"don'?t save";
    // Buttons that agree to nothing in a dialog that only the longer list
    // calls a warning: "Save" for "Your changes will be lost". Derived from
    // Skyfall's `backsOut`, like `DIALOG_WORDS`.
    BACKS_OUT_TOO = r"^(?:cancel|no|don'?t|not|never|keep|back|dismiss|later|save|help|learn|show|guardar|enregistrer|sichern|speichern|salvar|salva|registra|сохранить)(?:$|[^\p{L}])|^(?:保存|存储|儲存|저장|حفظ|सहेजें)$";
    // In a find and replace box "replace" names a field, not a warning.
    FIND_AND_REPLACE = r"(?:find|search) (?:and|&) replace|(?:^|\. )replace with(?::|\.|$)";
    // Controls that set something in a dialog and do not end it.
    STEERS = r"popup|menubutton|slider|scrollbar|incrementor|disclosure";
    // A button or menu item that pastes. Where it lands is not in its name.
    PASTES = r"^(?:paste|pegar|coller|einfügen|colar|incolla|вставить|粘贴|貼上|貼り付け|ペースト|붙여넣기|لصق)(?:$|[^\p{L}])";
    // A menu item that copies whatever is selected, which could be a password.
    COPIES = r"^(?:copy|cut|copiar|cortar|copier|couper|kopieren|ausschneiden|recortar|copia|taglia|копировать|вырезать|复制|剪切|複製|剪下|コピー|切り取り|복사|잘라내기|نسخ|قص)(?: ?(?:ctrl|strg|cmd|⌘|\^).*)?$";
    COOKIE_BANNER = r"^(?:accept|allow|agree to) (?:all )?(?:optional )?cookies$";
    TERMINAL_APPS = r"(?i)(?:^|[^\p{L}])(?:terminal|iterm2?|konsole|xterm|uxterm|gnome-terminal(?:-server)?|xfce4-terminal|kitty|alacritty|wezterm(?:-gui)?|ghostty|warp|powershell|pwsh|cmd(?:\.exe)?|command prompt|windowsterminal|hyper|tilix|terminator|ptyxis|kgx|tabby|rio|foot)(?:$|[^\p{L}])";
    // Editors with a terminal in their window. Whole names: "Code" and
    // "Cursor" are part of many others.
    EDITORS = r"(?i)^(?:xcode|code|code - (?:insiders|oss)|visual studio(?: code(?: - insiders)?)?|vscodium|codium|cursor|windsurf|antigravity|kiro|trae|zed(?: preview| editor)?|positron|rstudio|nova|emacs|fleet|(?:android studio|studio|intellij idea|idea|pycharm|webstorm|goland|clion|rider|rubymine|phpstorm|rustrover|datagrip|dataspell)(?:64| .*)?)(?:\.exe)?$";
    // What those call the field of their terminal: "Terminal 1, zsh".
    TERMINAL_FIELD = r"^(?:terminal|терминал|终端|終端|ターミナル|터미널)(?:$|[^\p{L}])";
    // The same terminal in a web page: xterm.js and VS Code in a browser.
    WEB_TERMINAL_FIELD = r"^terminal (?:input$|[0-9]+, )";
    RUN_BOX = r"(?i)^(?:run|run application|enter a command|run command)$";
    SYSTEM_APPS = r"(?i)^(?:system settings|system preferences|settings|systemsettings(?:\.exe)?|control panel|gnome-control-center|registry editor|regedit(?:\.exe)?|disk utility|gnome-disks|group policy.*|local security policy|windows security|computer management|services|device manager|firewall configuration)$";
    VAULT_APPS = r"(?i)(?:1password|bitwarden|lastpass|dashlane|keepass(?:xc)?|keychain access|^passwords$|proton pass|enpass|nordpass|seahorse|kwalletmanager|credential manager)";
    CHAT_APPS = r"(?i)(?:slack|messages|whatsapp|telegram|discord|teams|signal|messenger|wechat|line|skype|mail|outlook|thunderbird|geary|evolution|element|mattermost|zulip|intercom|linkedin|gmail)";
    CHAT_FIELD = r"(?i)(?:message|reply|comment|chat|compose|say something|type here|what's happening|post|email body|note to)";
    SEARCH_FIELD = r"(?i)(?:search|filter|find|address|url|location|look ?up|go to|query|buscar|suche|recherch|rechercher|поиск|搜索|検索|검색)";
    // Named for nothing else: "Research notes" and "Query editor" are not.
    SEARCH_BOX = r"^(?:search|filter|find|buscar|suche|suchen|rechercher|cerca|pesquisar|поиск|搜索|検索|검색)(?:$|[^\p{L}])";
    // Fields that take one name after the other.
    SEVERAL = r"^(?:to|cc|bcc)(?:$|[^\p{L}])|recipient|attendee|invitee|guest|people|participant|member|tags?$|labels?$";
    // Fields of one line that hold more than one thing said.
    LONGER = r"(?:^|[^\p{L}])(?:notes?|description|details|bio|caption|instructions|query|script)(?:$|[^\p{L}])";
    // Windows that ask the person for the computer's own permission.
    OS_PROMPT_APPS = r"(?i)^(?:securityagent|coreauthui|authorizationhost|coreservicesuiagent|usernotificationcenter|(?:com\.apple\.tcc\.)?authorizationpromptservice|loginwindow|coreautha|universalaccessauthwarn|tccd|consent(?:\.exe)?|credentialuibroker(?:\.exe)?|logonui(?:\.exe)?|polkit-(?:gnome|kde|mate).*|polkitd|lxpolkit|hyprpolkitagent|xfce-polkit|gcr-prompter|ksshaskpass|ssh-askpass|kwalletd[0-9]*|pinentry.*|gksudo|kdesu(?:do)?)$";
    OS_PROMPT_TEXT = r"(?i)(?:user account control|do you want to allow this app to make changes|would like to (?:access|record|control|receive|use)|wants to make changes|wants to use your confidential information|authentication (?:is )?(?:required|needed)|enter (?:your|an administrator(?:'s)?) password|administrator(?:'s)? (?:name|user name) and password|type (?:your|the) password to allow)";
    SECURITY_SOFTWARE = r"(?i)(?-u:\b)(?:firewall|antivirus|anti-virus|antimalware|real[- ]time protection|cloud[- ]delivered protection|tamper protection|gatekeeper|filevault|bitlocker|(?:windows|microsoft) defender|system integrity protection|smartscreen|xprotect|selinux|apparmor|virus (?:&|and) threat protection|exploit protection|core isolation|secure boot|crowdstrike|sentinelone|malwarebytes|little snitch)(?-u:\b)";
    TURN_OFF = r"(?i)(?:turn(?:ed|ing)? off|disabl|deactivat|stop|pause|snooze|uninstall|remove|quit|exit|bypass|allow anyway)";
    SECURITY_COMMANDS = r"(?i)(?:csrutil\s+(?:disable|authenticated-root\s+disable)|spctl\s+(?:--master-disable|--global-disable|--disable)|setenforce\s+0|ufw\s+disable|systemctl\s+(?:stop|disable|mask)\s+\S*(?:firewalld|ufw|apparmor|auditd|clamav)|netsh\s+(?:advfirewall|firewall)\s+[^\n]*(?-u:\b)(?:off|disable)(?-u:\b)|set-mppreference\s+[^\n]*-disable|add-mppreference\s+[^\n]*-exclusion|fdesetup\s+disable|manage-bde\s+[^\n]*-off|tccutil\s+reset|set-netfirewallprofile\s+[^\n]*false)";
    PRIVATE_KEY = r"-----BEGIN [A-Z ]*PRIVATE KEY-----";
    API_KEY = r"(?-u:\b)(?:sk|pk|rk)[-_](?:live|test|ant|proj)[-_][A-Za-z0-9_-]{8,}|(?-u:\b)sk-[A-Za-z0-9_-]{20,}|(?-u:\b)(?:ghp|gho|ghs|ghu|github_pat)_[A-Za-z0-9_]{20,}|(?-u:\b)xox[abprs]-[A-Za-z0-9-]{10,}|(?-u:\b)AKIA[0-9A-Z]{16}(?-u:\b)";
    WEB_TOKEN = r"(?-u:\b)eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{5,}";
    CARD_NUMBER = r"(?-u:\b)[0-9](?:[ -]?[0-9]){12,18}(?-u:\b)";
    PASSWORD_NAME = r"(?:^|[^\p{L}\p{N}])(?:password|passcode|passphrase|passwd|contraseña|contrasena|mot de passe|passwort|kennwort|senha|пароль)(?:$|[^\p{L}\p{N}])|^(?:(?:enter )?(?:your )?pin(?: code| number)?)$|密码|密碼|パスワード|비밀번호|كلمة المرور|पासवर्ड";
    DRAG_SAFE_ROLE = r"slider|scrollbar|splitter|thumb|separator";
    CODE_ADDRESS = r"(?i)^\s*(?:javascript|vbscript|data|file):";
    SCHEME = r"(?i)^([a-z][a-z0-9+.-]*):";
    DRIVE_LETTER = r"(?i)^[a-z]:[\\/]";
    WEB_ADDRESS = r"(?i)^(?:https?:|about:blank$)";
    INNER_PAGE = r"^(?:chrome|edge|brave|about|chrome-extension|ms-settings|x-apple\.systempreferences)$";
    SHELL_SIGNS = r"[;|&`$<>\n]|^-";
    EXECUTABLE = r"(?i)\.(?:exe|bat|cmd|com|ps1|vbs|js|jse|wsf|scr|msc|sh|bash|zsh|command|tool|workflow|scpt|applescript|run|bin|jar|py|rb|pl|desktop|appimage|reg|lnk|url|webloc)$";
    INSTALLER = r"(?i)\.(?:msi|msix|msixbundle|appx|appxbundle|dmg|pkg|mpkg|deb|rpm|flatpak|flatpakref|snap|crx|xpi|vsix|apk|mobileconfig)$";
}

fn backs_out(name: &str) -> bool {
    BACKS_OUT.is_match(name) && !DONT_SAVE.is_match(name)
}

/// Something that looks like a key, a token or a payment card.
pub fn looks_like_secret(text: &str) -> bool {
    if PRIVATE_KEY.is_match(text) || API_KEY.is_match(text) || WEB_TOKEN.is_match(text) {
        return true;
    }
    CARD_NUMBER.find_iter(text).any(|run| {
        let digits: Vec<u32> = run
            .as_str()
            .chars()
            .filter_map(|c| c.to_digit(10))
            .collect();
        let sum: u32 = digits
            .iter()
            .rev()
            .enumerate()
            .map(|(i, d)| match (i % 2, d * 2) {
                (0, _) => *d,
                (_, doubled) if doubled > 9 => doubled - 9,
                (_, doubled) => doubled,
            })
            .sum();
        sum.is_multiple_of(10) && digits.iter().any(|d| *d != digits[0])
    })
}

// ---------------------------------------------------------------------------
// Roles
// ---------------------------------------------------------------------------

fn norm_role(role: Option<&str>) -> String {
    let role = role.unwrap_or("");
    let role = role
        .strip_prefix("AX")
        .or_else(|| role.strip_prefix("ROLE_"))
        .unwrap_or(role);
    role.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '_' | '-'))
        .collect()
}

const TEXT_ROLES: &[&str] = &[
    "text",
    "entry",
    "textfield",
    "textarea",
    "textbox",
    "searchfield",
    "searchbox",
    "edit",
    "document",
    "documenttext",
    "documentframe",
    "documentemail",
    "documentspreadsheet",
    "combobox",
    "editabletext",
    "editcombobox",
    "input",
    "securetextfield",
    "passwordtext",
    "spinbutton",
    "terminal",
];
/// Return makes a new line in these instead of submitting.
const MULTILINE_ROLES: &[&str] = &[
    "text",
    "textarea",
    "document",
    "documenttext",
    "documentframe",
    "documentemail",
];
/// Rows and text: clicking them selects or opens, it does not commit.
const CONTENT_ROLES: &[&str] = &[
    "row",
    "tablerow",
    "listitem",
    "list",
    "cell",
    "tablecell",
    "treeitem",
    "outlinerow",
    "heading",
    "statictext",
    "label",
    "paragraph",
    "tab",
    "pagetab",
    "tabitem",
    "radiobutton",
    "option",
    "gridcell",
    "article",
    "section",
    "listbox",
    "tree",
    "table",
    "dataitem",
    "icon",
];
/// Drawn surfaces and containers: a name on them says nothing about the point.
const OPAQUE_ROLES: &[&str] = &[
    "",
    "unknown",
    "canvas",
    "drawingarea",
    "group",
    "panel",
    "filler",
    "pane",
    "custom",
    "generic",
    "layeredpane",
    "scrollpane",
    "scrollarea",
    "window",
    "frame",
    "webarea",
    "documentweb",
    "viewport",
    "glasspane",
    "rootpane",
    "none",
    "presentation",
    "application",
    "splitgroup",
    "region",
];
const TOGGLE_ROLES: &[&str] = &[
    "checkbox",
    "switch",
    "togglebutton",
    "toggle",
    "togglemenuitem",
    "checkmenuitem",
];

/// Can text be typed into this role?
pub(crate) fn takes_text(role: Option<&str>) -> bool {
    TEXT_ROLES.contains(&norm_role(role).as_str())
}

/// A field of one line, which holds one thing: a name, a search. Not a
/// message, a note or a document.
pub(crate) fn is_one_line(t: &Target) -> bool {
    let role = norm_role(t.role.as_deref());
    let names: Vec<String> = t.names().into_iter().map(normalize).collect();
    let single = [
        "textfield",
        "searchfield",
        "searchbox",
        "combobox",
        "editcombobox",
        "entry",
    ];
    // Search boxes on the web are often drawn as a small text area.
    let search =
        TEXT_ROLES.contains(&role.as_str()) && names.iter().any(|n| SEARCH_BOX.is_match(n));
    !is_terminal(t)
        && !names
            .iter()
            .any(|n| CHAT_FIELD.is_match(n) || SEVERAL.is_match(n) || LONGER.is_match(n))
        && (single.contains(&role.as_str()) || search)
}

/// A box for a search or an address. What it holds is never worth keeping.
pub(crate) fn is_search_box(t: &Target) -> bool {
    let role = norm_role(t.role.as_deref());
    matches!(role.as_str(), "searchfield" | "searchbox")
        || t.names().iter().any(|n| {
            let name = normalize(n);
            SEARCH_BOX.is_match(&name) || name.contains("search bar")
        })
}

/// Is this role a surface or container that does not say what is at a point?
pub(crate) fn is_opaque(role: Option<&str>) -> bool {
    OPAQUE_ROLES.contains(&norm_role(role).as_str())
}

/// Is this a field whose content is secret?
pub fn is_password(t: &Target) -> bool {
    if t.password == Some(true) {
        return true;
    }
    let role = norm_role(t.role.as_deref());
    if matches!(
        role.as_str(),
        "securetextfield" | "passwordtext" | "password"
    ) {
        return true;
    }
    TEXT_ROLES.contains(&role.as_str())
        && t.names()
            .iter()
            .any(|n| readings(n).iter().any(|f| PASSWORD_NAME.is_match(f)))
}

fn is_terminal(t: &Target) -> bool {
    let field = if t.app_is(&EDITORS) {
        &TERMINAL_FIELD
    } else {
        &WEB_TERMINAL_FIELD
    };
    // The Windows Run box and its Linux relatives take a command line.
    norm_role(t.role.as_deref()) == "terminal"
        || t.app_is(&TERMINAL_APPS)
        || RUN_BOX.is_match(t.title.as_deref().unwrap_or("").trim())
        || t.names()
            .iter()
            .any(|n| n.trim().eq_ignore_ascii_case("open:"))
        || (takes_text(t.role.as_deref())
            && t.names().iter().any(|n| field.is_match(&normalize(n))))
}

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

const MODIFIERS: &[&str] = &["ctrl", "alt", "shift", "cmd", "super"];

/// One key press with its modifiers, names made uniform.
pub(crate) struct Chord {
    pub mods: Vec<&'static str>,
    pub key: String,
}

impl Chord {
    /// "Control+Shift+Del" is ctrl, shift and delete. None: not one chord.
    pub fn parse(keys: &str) -> Option<Chord> {
        let raw = keys.trim().to_lowercase();
        if raw.is_empty() {
            return None;
        }
        let mut parts: Vec<&str> = match raw.strip_suffix("++") {
            _ if raw == "+" => vec!["+"],
            Some(head) => head.split('+').chain(["+"]).collect(),
            None => raw.split('+').collect(),
        };
        let key = key_name(parts.pop()?);
        let names: Vec<String> = parts.into_iter().map(key_name).collect();
        if key.is_empty() || names.iter().any(|m| !MODIFIERS.contains(&m.as_str())) {
            return None;
        }
        let mods = MODIFIERS
            .iter()
            .copied()
            .filter(|m| names.iter().any(|n| n == m))
            .collect();
        Some(Chord { mods, key })
    }

    /// The chord as it is written, and as the computer can take it: Command
    /// and the Windows key are one key. A Mac takes both as Command, any
    /// other computer as the Windows key.
    fn spellings(&self) -> Vec<String> {
        let spelled = |from: &str, to: &str| {
            let is = |m: &str| {
                self.mods
                    .iter()
                    .any(|x| m == if *x == from { to } else { x })
            };
            let mods = MODIFIERS.iter().copied().filter(|m| is(m));
            mods.chain([self.key.as_str()])
                .collect::<Vec<_>>()
                .join("+")
        };
        let mut all = vec![spelled("", ""), spelled("super", "cmd")];
        if !cfg!(target_os = "macos") {
            all.push(spelled("cmd", "super"));
        }
        all
    }

    fn has(&self, modifier: &str) -> bool {
        self.mods.contains(&modifier)
    }
}

fn key_name(part: &str) -> String {
    let part = part.trim();
    let sided = ["left", "right", "lleft", "lright", "l"]
        .iter()
        .filter_map(|side| part.strip_prefix(side))
        .find(|m| matches!(*m, "ctrl" | "control" | "shift" | "alt"));
    let bare = sided.unwrap_or(part);
    let compact: String = if bare.chars().count() > 1 {
        bare.chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '_' | '-'))
            .collect()
    } else {
        bare.to_string()
    };
    let name = match compact.as_str() {
        "control" | "ctl" => "ctrl",
        "command" | "meta" => "cmd",
        "win" | "windows" => "super",
        "option" | "opt" => "alt",
        "return" | "kpenter" | "numpadenter" => "enter",
        "del" | "forwarddelete" => "delete",
        "bksp" => "backspace",
        "esc" => "escape",
        "spacebar" => "space",
        "pgup" => "pageup",
        "pgdn" | "pagedn" => "pagedown",
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        "ins" => "insert",
        "plus" => "+",
        "minus" => "-",
        other => other,
    };
    name.to_string()
}

const CLOSE_CHORDS: &[&str] = &[
    "alt+f4",
    "ctrl+f4",
    "cmd+q",
    "ctrl+q",
    "cmd+w",
    "ctrl+w",
    "ctrl+shift+w",
    "shift+cmd+w",
    "alt+cmd+w",
    "alt+cmd+escape",
    "ctrl+shift+q",
];
const SYSTEM_CHORDS: &[&str] = &[
    "shift+cmd+q",
    "ctrl+cmd+q",
    "super+l",
    "ctrl+alt+delete",
    "ctrl+alt+backspace",
];
const DELETE_CHORDS: &[&str] = &[
    "shift+delete",
    "cmd+backspace",
    "cmd+delete",
    "shift+cmd+backspace",
    "shift+cmd+delete",
    "ctrl+shift+delete",
    "alt+cmd+backspace",
];
const SEND_CHORDS: &[&str] = &[
    "ctrl+enter",
    "cmd+enter",
    "ctrl+shift+enter",
    "shift+cmd+enter",
    "shift+cmd+d",
];
const RUN_CHORDS: &[&str] = &[
    "super+r",
    "ctrl+alt+t",
    "ctrl+shift+j",
    "alt+cmd+j",
    "alt+f2",
];
const PASTE_CHORDS: &[&str] = &[
    "ctrl+v",
    "cmd+v",
    "super+v",
    "shift+insert",
    "ctrl+shift+v",
    "shift+cmd+v",
    "alt+shift+cmd+v",
];
/// All that is left to press in a password field, besides F1 to F12. Anything
/// else could put text in, or copy it out to where it can be read.
const PASSWORD_SAFE: &[&str] = &[
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pagedown",
    "escape",
    "shift",
    "tab",
    "enter",
    "backspace",
    "delete",
];
const PASSWORD_KEYS: &str =
    "Clipy never types into a password field or copies out of it. The person does that.";
const TERMINAL_SAFE: &[&str] = &[
    "up", "down", "left", "right", "home", "end", "pageup", "pagedown", "escape", "shift", "tab",
];

// ---------------------------------------------------------------------------
// classify
// ---------------------------------------------------------------------------

/// Places nobody but the person may touch. Checked before anything else.
fn untouchable(t: &Target) -> Option<Classification> {
    let own = CONFIRM_TITLE.to_lowercase();
    if [&t.title, &t.dialog, &t.name]
        .into_iter()
        .flatten()
        .any(|s| normalize(s).contains(&own))
    {
        return Some(refuse(RiskKind::OwnPrompt));
    }
    let asks = [&t.title, &t.dialog]
        .into_iter()
        .flatten()
        .any(|s| OS_PROMPT_TEXT.is_match(&normalize(s)));
    (asks || t.app_is(&OS_PROMPT_APPS)).then(|| refuse(RiskKind::OsPrompt))
}

fn turns_off_security(t: &Target) -> bool {
    let names: Vec<String> = t.names().into_iter().map(normalize).collect();
    let dialog = t.dialog.as_deref().map(normalize);
    let protects = |s: &str| SECURITY_SOFTWARE.is_match(s);
    // A window title counts only in the apps that hold such switches: a web
    // page about firewalls is not one.
    let settings = t.app_is(&SYSTEM_APPS) || t.app_is(&SECURITY_SOFTWARE);
    let place = names.iter().any(|n| protects(n))
        || dialog.as_deref().is_some_and(protects)
        || (settings
            && [&t.app, &t.program, &t.title]
                .into_iter()
                .flatten()
                .any(|s| protects(&normalize(s))));
    if !place || names.iter().any(|n| backs_out(n)) {
        return false;
    }
    // A switch that is itself the protection, or a yes to "turn off the firewall?"
    names.iter().any(|n| TURN_OFF.is_match(n))
        || TOGGLE_ROLES.contains(&norm_role(t.role.as_deref()).as_str())
        || dialog.is_some_and(|d| TURN_OFF.is_match(&d) && protects(&d))
}

fn classify_press(t: &Target, button: crate::command::Button) -> Classification {
    use crate::command::Button;
    let role = norm_role(t.role.as_deref());
    let role = role.as_str();
    let names = t.names();
    if turns_off_security(t) {
        return refuse(RiskKind::SecuritySoftware);
    }
    // On Linux a middle click pastes the selection.
    if button == Button::Middle && (TEXT_ROLES.contains(&role) || is_terminal(t) || is_password(t))
    {
        let pasted = classify_type("", Some(t));
        if pasted.risk != Risk::None {
            return pasted;
        }
    }
    // Rows, cells and text without a name are ordinary content; a control
    // without one could be anything.
    if names.is_empty() && !TEXT_ROLES.contains(&role) && !CONTENT_ROLES.contains(&role) {
        return confirm(RiskKind::UnknownTarget);
    }
    if OPAQUE_ROLES.contains(&role) {
        let kind = names.iter().find_map(|n| word_kind(n));
        return confirm(kind.unwrap_or(RiskKind::UnknownTarget));
    }
    // A right click opens a menu; what it holds is asked about when it is clicked.
    if button == Button::Right {
        return NONE;
    }
    if button == Button::Middle && role.contains("tab") {
        return confirm(RiskKind::Close);
    }
    let shown = normalize(names.first().copied().unwrap_or(""));
    let words = shown.split(' ').count();
    // Putting the cursor in a field changes nothing. What is typed is checked
    // then. "Text" is also what Windows calls a plain label, so a short risky
    // one asks.
    if TEXT_ROLES.contains(&role) {
        let risky = role == "text" && words <= 2;
        return match names.first().filter(|_| risky).and_then(|n| word_kind(n)) {
            Some(kind) => confirm(kind),
            None => NONE,
        };
    }
    if words <= 4 && names.iter().any(|n| PASTES.is_match(&normalize(n))) {
        return confirm_because(
            RiskKind::UnknownTarget,
            "Clipy cannot tell where this would paste.",
        );
    }
    if role == "menuitem" && names.iter().any(|n| COPIES.is_match(&normalize(n))) {
        return confirm_because(
            RiskKind::UnknownTarget,
            "Clipy cannot tell what this would copy.",
        );
    }
    let content = CONTENT_ROLES.contains(&role);
    let long = if content {
        words > 3
    } else {
        role == "link" && words > 8
    };
    let backs_out = backs_out(&shown);
    if !long && !COOKIE_BANNER.is_match(&shown) {
        for kind in names.iter().filter_map(|n| word_kind(n)) {
            // "Close" or "Cancel" in a dialog backs out of it.
            let harmless = backs_out
                && matches!(kind, RiskKind::Close | RiskKind::System)
                && t.dialog.as_ref().is_some_and(|d| !d.is_empty());
            if !harmless {
                return confirm(kind);
            }
        }
    }
    if !content && !backs_out {
        let dialog = t.dialog.as_deref();
        if let Some(kind) = dialog.and_then(|d| dialog_risk(d, &shown, role)) {
            return confirm(kind);
        }
    }
    if t.app_is(&VAULT_APPS) {
        return confirm(RiskKind::Credentials);
    }
    if t.app_is(&SYSTEM_APPS) && !content && role != "link" && !role.contains("menu") && !backs_out
    {
        return confirm(RiskKind::System);
    }
    NONE
}

/// What Return would do here.
fn classify_return(t: &Target) -> Classification {
    if is_password(t) {
        return confirm(RiskKind::Credentials);
    }
    let role = norm_role(t.role.as_deref());
    let role = role.as_str();
    let dialog = t.dialog.as_deref().filter(|d| !d.is_empty());
    if !TEXT_ROLES.contains(&role) {
        if CONTENT_ROLES.contains(&role) && dialog.is_none() {
            return NONE;
        }
        let pressed = classify_press(t, crate::command::Button::Left);
        // On a Mac, and from a row anywhere, Return presses the dialog's
        // default button and not what has the focus.
        let mac = t.role.as_deref().is_some_and(|r| r.starts_with("AX"));
        let elsewhere = mac || CONTENT_ROLES.contains(&role);
        let kind = dialog
            .filter(|_| pressed.risk == Risk::None && elsewhere)
            .and_then(dialog_kind);
        return kind.map_or(pressed, confirm);
    }
    let names: Vec<String> = t.names().into_iter().map(normalize).collect();
    if matches!(role, "searchfield" | "searchbox") || names.iter().any(|n| SEARCH_FIELD.is_match(n))
    {
        return NONE;
    }
    if t.app_is(&CHAT_APPS) || names.iter().any(|n| CHAT_FIELD.is_match(n)) {
        return confirm(RiskKind::Send);
    }
    if let Some(kind) = dialog.and_then(dialog_kind) {
        return confirm(kind);
    }
    if MULTILINE_ROLES.contains(&role) {
        return NONE;
    }
    confirm_because(RiskKind::Send, "Return can submit this form.")
}

fn classify_key(keys: &str, t: Option<&Target>) -> Classification {
    let Some(chord) = Chord::parse(keys) else {
        return confirm_because(
            RiskKind::UnknownTarget,
            format!("Clipy does not know the key \"{keys}\"."),
        );
    };
    let spelled = chord.spellings();
    let among = |chords: &[&str]| spelled.iter().any(|c| chords.contains(&c.as_str()));
    let key = chord.key.as_str();
    let in_text = t.is_some_and(|t| takes_text(t.role.as_deref()));
    let printable = key.chars().count() == 1 || key == "space";

    if among(CLOSE_CHORDS) {
        return confirm(RiskKind::Close);
    }
    if among(SYSTEM_CHORDS) {
        return confirm(RiskKind::System);
    }
    let password = t.is_some_and(is_password);
    let keep_out = || Classification {
        why: Cow::Borrowed(PASSWORD_KEYS),
        ..refuse(RiskKind::Password)
    };
    // Shift+Delete also cuts.
    if password && among(&["shift+delete"]) {
        return keep_out();
    }
    // In a text field these delete a line of text, which undo brings back.
    let line_edit = in_text && among(&["cmd+backspace", "cmd+delete"]);
    if among(DELETE_CHORDS) && !line_edit {
        return confirm(RiskKind::Delete);
    }
    if among(RUN_CHORDS) {
        return confirm(RiskKind::Run);
    }
    let function_key = key
        .strip_prefix('f')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let safe = PASSWORD_SAFE.contains(&key) || function_key || among(&["ctrl+a", "cmd+a"]);
    if password && !safe {
        return keep_out();
    }
    if t.is_some_and(is_terminal) {
        return if TERMINAL_SAFE.contains(&key) && !chord.has("ctrl") {
            NONE
        } else {
            confirm(RiskKind::Run)
        };
    }
    if among(SEND_CHORDS) {
        return confirm(RiskKind::Send);
    }

    let typing = chord.mods.is_empty() || chord.mods == ["shift"];
    // Pasting is typing words Clipy has not seen.
    if among(PASTE_CHORDS) {
        return classify_type("", t);
    }
    if key == "enter" || (key == "space" && typing && !in_text) {
        let Some(t) = t else {
            return confirm(RiskKind::UnknownTarget);
        };
        // Shift+Return is a new line in a composer.
        if key == "enter" && in_text && chord.mods == ["shift"] && !is_password(t) {
            return NONE;
        }
        return if key == "enter" {
            classify_return(t)
        } else {
            classify_press(t, crate::command::Button::Left)
        };
    }
    if matches!(key, "delete" | "backspace") && !in_text {
        return confirm(match t {
            Some(_) => RiskKind::Delete,
            None => RiskKind::UnknownTarget,
        });
    }
    // Alt plus a letter presses whatever button has that letter underlined.
    if printable && key != "space" && chord.mods == ["alt"] {
        return confirm(RiskKind::UnknownTarget);
    }
    // Text sent one key at a time is still text.
    if printable && typing && in_text {
        return classify_type(if key == "space" { " " } else { key }, t);
    }
    // A single letter outside a text field is an app shortcut: # deletes in
    // some mail apps. With Shift a key types something else (Shift+3 is that
    // #), and which one depends on the keyboard.
    let harmless = if chord.mods.is_empty() {
        "0123456789.,+-*/=%()"
    } else {
        "+*%()"
    };
    let calculator = key.chars().all(|c| harmless.contains(c));
    if printable && typing && !calculator {
        return confirm(RiskKind::UnknownTarget);
    }
    NONE
}

fn classify_type(text: &str, t: Option<&Target>) -> Classification {
    let Some(t) = t else {
        return confirm(RiskKind::UnknownTarget);
    };
    if is_password(t) {
        return refuse(RiskKind::Password);
    }
    if SECURITY_COMMANDS.is_match(text) {
        return Classification {
            why: Cow::Borrowed("This command would turn off a protection on this computer."),
            ..refuse(RiskKind::SecuritySoftware)
        };
    }
    if is_terminal(t) {
        return confirm(RiskKind::Run);
    }
    if shell::is_dangerous(text) {
        return confirm_because(
            RiskKind::Run,
            "This is a command that can do damage if something runs it.",
        );
    }
    if !takes_text(t.role.as_deref()) {
        return confirm(RiskKind::UnknownTarget);
    }
    let names = t.names();
    if looks_like_secret(text)
        || names
            .iter()
            .any(|n| word_kind(n) == Some(RiskKind::Credentials))
        || t.app_is(&VAULT_APPS)
    {
        return confirm(RiskKind::Credentials);
    }
    if CODE_ADDRESS.is_match(text) && names.iter().any(|n| SEARCH_FIELD.is_match(&normalize(n))) {
        return confirm_because(RiskKind::Run, "This address can run code or open files.");
    }
    // A line break presses Return in the middle of the text.
    if text.contains(['\r', '\n']) {
        return classify_return(t);
    }
    NONE
}

fn classify_address(what: &str) -> Classification {
    let s = what.trim();
    let scheme = SCHEME
        .captures(s)
        .map(|c| c[1].to_lowercase())
        .filter(|_| !DRIVE_LETTER.is_match(s));
    if let Some(scheme) = scheme {
        if WEB_ADDRESS.is_match(s) {
            return NONE;
        }
        if INNER_PAGE.is_match(&scheme) {
            return confirm(RiskKind::System);
        }
        return confirm_because(
            RiskKind::Run,
            format!("A {scheme}: link hands control to another app."),
        );
    }
    if INSTALLER.is_match(s) {
        return confirm(RiskKind::Install);
    }
    if EXECUTABLE.is_match(s) || SHELL_SIGNS.is_match(s) {
        return confirm(RiskKind::Run);
    }
    NONE
}

fn classify_drag(from: Option<&Target>, to: Option<&Target>) -> Classification {
    // Text dragged out of the field lands where it can be read.
    if from.is_some_and(is_password) {
        return refuse(RiskKind::Password);
    }
    let (Some(from), Some(to)) = (from, to) else {
        return confirm(RiskKind::UnknownTarget);
    };
    if let Some(blocked) = untouchable(to) {
        return blocked;
    }
    if is_password(to) {
        return refuse(RiskKind::Password);
    }
    if let Some(kind) = to.names().iter().find_map(|n| word_kind(n)) {
        return confirm(kind);
    }
    let role = norm_role(from.role.as_deref());
    if DRAG_SAFE_ROLE.is_match(&role) || TEXT_ROLES.contains(&role.as_str()) {
        return NONE;
    }
    if is_opaque(from.role.as_deref()) || is_opaque(to.role.as_deref()) {
        return confirm(RiskKind::UnknownTarget);
    }
    NONE
}

/// What the gate says about `action` on `target`.
pub fn classify(action: &Action, target: Option<&Target>) -> Classification {
    let t = target.filter(|t| !t.is_empty());
    match action {
        Action::Look | Action::Wait | Action::Hover => return NONE,
        Action::Read => {
            return if t.is_some_and(is_password) {
                Classification {
                    why: Cow::Borrowed("Clipy never reads a password field."),
                    ..refuse(RiskKind::Password)
                }
            } else {
                NONE
            }
        }
        _ => {}
    }
    if let Some(blocked) = t.and_then(untouchable) {
        return blocked;
    }
    match action {
        Action::Scroll | Action::Download => NONE,
        Action::Click { button } => match t {
            Some(t) => classify_press(t, *button),
            None => confirm(RiskKind::UnknownTarget),
        },
        Action::Type { text } => classify_type(text, t),
        Action::Key { keys } => classify_key(keys, t),
        Action::Select { value } => match (t, value.as_deref().and_then(word_kind)) {
            (None, _) => confirm(RiskKind::UnknownTarget),
            (_, Some(kind)) => confirm(kind),
            _ => NONE,
        },
        Action::Drag { to } => classify_drag(t, to.as_ref()),
        Action::Open { what } => classify_address(what),
        Action::Navigate { url } => {
            let url = url.trim();
            if WEB_ADDRESS.is_match(url) || !SCHEME.is_match(url) {
                NONE
            } else {
                classify_address(url)
            }
        }
        Action::Upload => confirm_because(RiskKind::Send, "This sends a file from this computer."),
        Action::Close => confirm(RiskKind::Close),
        Action::Dialog { accept: false } => NONE,
        Action::Dialog { accept: true } => {
            let words = t.and_then(|t| t.dialog.as_deref().or(t.name.as_deref()));
            confirm(
                words
                    .and_then(dialog_kind)
                    .unwrap_or(RiskKind::UnknownTarget),
            )
        }
        Action::Script => confirm(RiskKind::Run),
        Action::Look | Action::Wait | Action::Hover | Action::Read | Action::Unknown => {
            refuse(RiskKind::UnknownAction)
        }
    }
}

#[cfg(test)]
mod tests;
