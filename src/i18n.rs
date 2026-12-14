// Window texts in English and Slovak. The language follows Windows unless config.json says "en" or "sk".
// This is the only source file with Slovak text; the command line, the log and error output are English only.
// One table row holds both languages, so the compiler keeps every key complete.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Sk,
}

macro_rules! texts {
    ($($key:ident => ($en:expr, $sk:expr),)*) => {
        /// Keys of all window texts. `{0}`, `{1}` are filled by `tf`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum T {
            $($key,)*
        }

        /// Every key once, for the tests.
        pub const ALL: &[T] = &[$(T::$key,)*];

        fn pair(key: T) -> (&'static str, &'static str) {
            match key {
                $(T::$key => ($en, $sk),)*
            }
        }
    };
}

texts! {
    TitlePresent => ("You have priority", "Ty máš prednosť"),
    TitleAway => ("AI at full speed", "AI naplno"),
    TitleGame => ("Game", "Hra"),
    TitleVram => ("VRAM almost full", "Grafická pamäť takmer plná"),
    SentencePresent => ("Background work runs slower, full speed {0} after you leave the PC.", "Práca na pozadí beží pomalšie, naplno pôjde {0} po tom, čo odídeš od PC."),
    SentenceAway => ("You have been away {0}, background work runs at full speed.", "Si preč {0}, práca na pozadí ide naplno."),
    SentenceAwayStreaming => ("You have been away {0}, full speed, only {1} yield to media streaming.", "Si preč {0}, práca na pozadí ide naplno, len {1} ustúpia prenosu médií."),
    GamePrefix => ("You are playing.", "Hráš."),
    GameLowest => ("Background work runs at the lowest priority", "Práca na pozadí beží na najnižšej priorite"),
    GameSlotsHeld => ("queued heavy jobs wait", "ťažké príkazy čakajú"),
    GameVramFreed => ("VRAM is freed", "grafická pamäť je uvoľnená"),
    SentenceVram => ("VRAM is almost full, last taken by {0}.", "Grafická pamäť je takmer plná, naposledy ju zabrala skupina {0}."),
    SentenceVramNoName => ("VRAM is almost full.", "Grafická pamäť je takmer plná."),
    Closing => ("yieldwren is quitting, every priority is back.", "yieldwren končí, všetko som vrátil."),
    TipPresent => ("yieldwren: You have priority", "yieldwren: Ty máš prednosť"),
    TipAway => ("yieldwren: AI at full speed", "yieldwren: AI naplno"),
    TipGame => ("yieldwren: game, background at the lowest priority", "yieldwren: hra, AI na najnižšej priorite"),
    TipVram => ("yieldwren: VRAM {0}", "yieldwren: grafická pamäť {0}"),
    TipDemo => ("yieldwren (demo): {0}", "yieldwren (ukážka): {0}"),
    TipObserve => ("yieldwren (observe): {0}", "yieldwren (pozorovanie): {0}"),
    GameManual => ("turned on by hand", "zapnutý ručne"),
    GameAutoOn => ("turned on by itself, a game runs full screen", "zapol sa sám, hra beží cez celý monitor"),
    GameAutoReady => ("turns on by itself for a full screen game", "zapne sa sám pri hre cez celý monitor"),
    GameOff => ("turn it on with this switch", "zapneš ho týmto vypínačom"),
    BubbleFreeVram => ("Free the VRAM of the model and ComfyUI", "Uvoľniť z pamäte model aj ComfyUI"),
    BubbleResume => ("Resume {0}", "Obnoviť: {0}"),
    BubbleEndConfirm => ("Click again to end the processes", "Klikni ešte raz a procesy sa ukončia"),
    BubbleEnd => ("End orphaned processes", "Ukončiť opustené procesy"),
    BubblePauseGame => ("Pause {0}, resumes by itself after the game", "Pozastaviť: {0} (po hre sa samo obnoví)"),
    BubblePause => ("Pause {0}", "Pozastaviť: {0}"),
    RowFreed => ("freed from memory", "uvoľnené z pamäte"),
    RowPaused => ("paused", "pozastavené"),
    RowLowest => ("lowest priority", "najnižšia priorita"),
    WholePc => ("Whole PC", "Celé PC"),
    WholePcHung => ("{0} is not responding", "{0} neodpovedá"),
    WholePcLastMinute => ("last minute", "za poslednú minútu"),
    WholePcRam => ("RAM {0}", "RAM {0}"),
    VramNoticeTitle => ("VRAM is almost full", "Grafická pamäť je takmer plná"),
    VramNoticeLast => ("{0}, last taken by {1}.", "{0}, naposledy ju zabrala skupina {1}."),
    VramNoticeValue => ("{0}.", "{0}."),
    VramNoticeFooter => ("It is only a warning, you can free memory in the yieldwren panel.", "Je to len upozornenie, pamäť môžeš uvoľniť v okienku yieldwren."),
    VramUnknown => ("unknown", "nezistená"),
    Groups => ("Groups", "Skupiny"),
    Cpu => ("CPU", "Procesor"),
    Gpu => ("GPU", "Grafika"),
    Ram => ("RAM", "RAM"),
    WaitsWhilePlaying => ("In the background while you play", "V pozadí, kým hráš"),
    PausedTitle => ("Paused", "Pozastavené"),
    GameMode => ("Game mode", "Herný režim"),
    Vram => ("VRAM", "Grafická pamäť"),
    Settings => ("Settings", "Nastavenia"),
    SetAway => ("Full speed after you leave", "AI naplno po odchode"),
    SetAwayHint => ("after how many minutes without mouse and keyboard", "po koľkých minútach bez myši a klávesnice"),
    Minutes => ("{0} min", "{0} min"),
    SetGameAuto => ("Game mode by itself", "Herný režim zapínať sám"),
    SetGameAutoHint => ("a full screen window that uses the GPU heavily or comes from a game folder", "okno cez celý monitor, ktoré silno používa grafiku alebo je z priečinka hier"),
    SetStart => ("Start with Windows", "Spúšťať s Windows"),
    SetStartHint => ("off by default, a shortcut in your Startup folder", "predvolene vypnuté, odkaz v priečinku Po spustení"),
    SetLocalModels => ("Free VRAM through Ollama and ComfyUI", "Uvoľňovať grafickú pamäť"),
    SetLocalModelsHint => ("only 127.0.0.1, off by default", "cez Ollama a ComfyUI, len 127.0.0.1, predvolene vypnuté"),
    SetLanguage => ("Language", "Jazyk"),
    LangAuto => ("Automatic (Windows)", "Automaticky (podľa Windows)"),
    LangEn => ("English", "English"),
    LangSk => ("Slovenčina", "Slovenčina"),
    LangAutoShort => ("Auto", "Auto"),
    LangEnShort => ("EN", "EN"),
    LangSkShort => ("SK", "SK"),
    SetFooter => (
        "Never changed: you, system processes and your apps. On quit, or at the next start after a crash, everything yieldwren changed goes back.",
        "Nikdy sa nemenia: Ty, systém a Tvoje programy. Pri ukončení alebo pri ďalšom štarte po páde sa vráti všetko, čo yieldwren zmenil."
    ),
    Version => ("yieldwren {0}", "yieldwren {0}"),
    MenuQuit => ("Quit", "Ukončiť"),
    StartOffer => ("Start yieldwren with Windows?", "Spúšťať yieldwren s Windows?"),
    StartOfferHint => ("a shortcut in your Startup folder, you can change it in Settings", "odkaz v priečinku Po spustení, zmeníš to v Nastaveniach"),
    Yes => ("Yes", "Áno"),
    NotNow => ("Not now", "Teraz nie"),
    ObserveBanner => ("Observe only: nothing is changed", "Len pozorovanie: nič sa nemení"),
    ErrConfigCorrupt => ("config.json was corrupt, defaults are used (the old file is config.corrupt.json).", "config.json bol poškodený, používam predvolené (starý súbor je config.corrupt.json)."),
    ErrConfigUnreadable => ("config.json cannot be read, defaults are used and nothing is saved.", "config.json sa nedá prečítať, používam predvolené a nič neukladám."),
    ErrGameOffLocked => ("Game mode turned off because you locked the PC.", "Herný režim som vypol, lebo si zamkol PC."),
    ErrGameOffIdle => ("Game mode turned off after an hour without mouse and keyboard.", "Herný režim som vypol po hodine bez myši a klávesnice."),
    ErrGameOffIdleSlots => (
        "Game mode turned off after an hour without mouse and keyboard, queued heavy jobs no longer wait. It turns on again when you touch the mouse or keyboard.",
        "Herný režim som vypol po hodine bez myši a klávesnice, ťažké príkazy už nečakajú. Keď sa myši alebo klávesnice dotkneš, zapne sa znova."
    ),
    ErrFreeVram => ("VRAM could not be freed completely: {0}.", "Grafickú pamäť sa nepodarilo celú uvoľniť: {0}."),
    ErrFreeVramTimeout => ("Freeing VRAM did not answer in time, try again.", "Uvoľnenie grafickej pamäte neodpovedalo včas, skús to znova."),
    ErrSaveNoFolder => ("Settings cannot be saved (no data folder), they apply until you quit.", "Nastavenia sa nedajú uložiť (chýba priečinok dát), platia len do ukončenia."),
    ErrSaveNotLoaded => ("config.json could not be read, nothing was saved.", "config.json sa nedal prečítať, nič sa neuložilo."),
    ConfigChanged => ("config.json changed outside, nothing saved", "config.json sa zmenil mimo appky, nič sa neuložilo"),
    NotSaved => ("Not saved: {0}", "Neuložené: {0}"),
    ErrOtherToolNoPause => ("Another priority tool is running, nothing is paused.", "Beží iný nástroj na priority, nič nepozastavím."),
    ErrPauseUnderSlot => ("This group runs under a job queue slot, so it is not paused (the queued job would lose time).", "Táto skupina beží pod slotom fronty úloh, preto ju nepozastavím (úloha by prišla o čas)."),
    ErrPauseNotAllowed => ("This group is never paused, only its priority is lowered.", "Túto skupinu nepozastavujem, len znižujem jej prioritu."),
    ErrOtherToolNoEnd => ("Another priority tool is running, nothing is ended.", "Beží iný nástroj na priority, nič neukončím."),
    ErrEndOnlyOrphans => ("Only orphaned processes can be ended.", "Ukončiť sa dajú len opustené procesy."),
    ErrEndUnderSlot => ("The orphaned processes run under a job queue slot, so they are not ended.", "Opustené procesy bežia pod slotom fronty úloh, preto ich neukončím."),
    ErrEndFailed => ("The orphaned processes could not be ended (they ended already or Windows refused).", "Opustené procesy sa nepodarilo ukončiť (už skončili alebo Windows odmietol)."),
    ErrNoDataFolder => ("There is no data folder (neither APPDATA nor USERPROFILE), so yieldwren changes nothing.", "Chýba priečinok dát (APPDATA ani USERPROFILE), yieldwren preto nič nemení."),
    OtherTool => ("Another priority tool is running ({0}), yieldwren changes nothing.", "Beží iný nástroj na priority ({0}), yieldwren nič nemení."),
    ErrNoHooks => (
        "Real input cannot be watched, presence comes from the last Windows input, which also counts synthetic mouse movement.",
        "Skutočný vstup sa nedá sledovať, prítomnosť beriem z posledného vstupu Windows, ktorý ráta aj umelý pohyb myši."
    ),
    ErrOtherInstance => ("Another yieldwren runs with this journal, so this one changes nothing.", "S týmto denníkom už beží iný yieldwren, tento preto nič nemení."),
    ErrRulesUnreadable => ("The rules file {0} cannot be read, built-in rules are used.", "Súbor pravidiel {0} sa nedá prečítať, používam vstavané pravidlá."),
    RulesBroken => ("The rules file {0} has an error, built-in rules are used.", "Súbor pravidiel {0} má chybu, platia vstavané pravidlá."),
    ErrRulesSkipped => ("Some items in the rules file were not understood ({0}), the rest applies.", "Niektorým položkám v súbore pravidiel nerozumiem (počet {0}), ostatné platia."),
    ErrJournalWrite => ("The journal cannot be written ({0}), so nothing is changed now.", "Denník sa nedá zapísať ({0}), preto teraz nič nemením."),
    ErrJournalUnreadable => ("The journal of changes cannot be read ({0}).", "Denník zmien sa nedá prečítať ({0})."),
    ErrJournalCorrupt => (
        "The journal of changes was corrupt, it was renamed to journal.corrupt.json; processes from it were not restored.",
        "Denník zmien bol poškodený, premenoval som ho na journal.corrupt.json; procesy z neho sa neobnovili."
    ),
    ErrJournalSkipped => (
        "Invalid items in the journal of changes were skipped ({0}), the rest was restored; a copy is in journal.corrupt.json.",
        "V denníku zmien som preskočil neplatné položky (počet {0}), ostatné som obnovil; kópia je v journal.corrupt.json."
    ),
    GroupYou => ("You", "Ty"),
    GroupSystem => ("System", "Systém"),
    GroupAiAgents => ("AI agents", "AI agenti"),
    GroupLocalModels => ("Local models", "Lokálne modely"),
    GroupComfyUi => ("ComfyUI", "ComfyUI"),
    GroupRenders => ("Renders", "Rendery"),
    GroupTraining => ("Training", "Tréning"),
    GroupBuilds => ("Builds", "Zostavy"),
    GroupEmulators => ("Emulators", "Emulátory"),
    GroupMediaServers => ("Media servers", "Mediálne servery"),
    GroupOrphans => ("Orphaned", "Opustené"),
}

/// The text template of a key in a language.
pub fn text(lang: Lang, key: T) -> &'static str {
    let (en, sk) = pair(key);
    match lang {
        Lang::En => en,
        Lang::Sk => sk,
    }
}

/// The text of a key with `{0}`, `{1}`, ... replaced by the arguments.
pub fn tf(lang: Lang, key: T, args: &[&str]) -> String {
    let mut s = text(lang, key).to_string();
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), a);
    }
    s
}

/// Names of the built-in groups (en, sk) by the group id in the rules.
pub fn builtin_group_name(id: &str) -> Option<(&'static str, &'static str)> {
    let key = match id {
        "you" => T::GroupYou,
        "system" => T::GroupSystem,
        "ai_agents" => T::GroupAiAgents,
        "local_models" => T::GroupLocalModels,
        "comfyui" => T::GroupComfyUi,
        "renders" => T::GroupRenders,
        "training" => T::GroupTraining,
        "builds" => T::GroupBuilds,
        "emulators" => T::GroupEmulators,
        "media_servers" => T::GroupMediaServers,
        "orphans" => T::GroupOrphans,
        _ => return None,
    };
    Some(pair(key))
}

/// "27%" in English, "27 %" in Slovak (whole percent).
pub fn percent(lang: Lang, v: f32) -> String {
    let n = v.max(0.0).round() as i64;
    match lang {
        Lang::En => format!("{n}%"),
        Lang::Sk => format!("{n} %"),
    }
}

/// A number with one decimal place: "37.2" in English, "37,2" in Slovak.
pub fn decimal(lang: Lang, v: f64) -> String {
    let s = format!("{v:.1}");
    match lang {
        Lang::En => s,
        Lang::Sk => s.replace('.', ","),
    }
}

/// "6.2 of 8 GB" or "6,2 z 8 GB" (a whole total without the decimal place).
pub fn amount_of(lang: Lang, taken_gb: f64, total_gb: f64) -> String {
    let total = if (total_gb - total_gb.round()).abs() < 0.05 { format!("{}", total_gb.round() as i64) } else { decimal(lang, total_gb) };
    let of = match lang {
        Lang::En => "of",
        Lang::Sk => "z",
    };
    format!("{} {of} {total} GB", decimal(lang, taken_gb))
}

/// Minutes after "for" or "in": en "1 minute", "5 minutes"; sk accusative "1 minútu", "2 minúty", "5 minút".
pub fn minutes(lang: Lang, n: u32) -> String {
    match (lang, n) {
        (Lang::En, 1) => "1 minute".into(),
        (Lang::En, n) => format!("{n} minutes"),
        (Lang::Sk, 1) => "1 minútu".into(),
        (Lang::Sk, 2..=4) => format!("{n} minúty"),
        (Lang::Sk, n) => format!("{n} minút"),
    }
}

/// Process count for a row subtitle: en "1 process", "3 processes"; sk "1 proces", "3 procesy", "5 procesov".
pub fn processes(lang: Lang, n: u32) -> String {
    match (lang, n) {
        (Lang::En, 1) => "1 process".into(),
        (Lang::En, n) => format!("{n} processes"),
        (Lang::Sk, 1) => "1 proces".into(),
        (Lang::Sk, 2..=4) => format!("{n} procesy"),
        (Lang::Sk, n) => format!("{n} procesov"),
    }
}

/// Joins names for a sentence: "a", "a and b", "a, b and c" (sk "a a b", "a, b a c").
pub fn join_list(lang: Lang, names: &[&str]) -> String {
    let and = match lang {
        Lang::En => "and",
        Lang::Sk => "a",
    };
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} {and} {last}", rest.join(", ")),
    }
}

/// Language from a Windows language id: primary language 0x1B is Slovak, anything else English.
pub fn lang_from_langid(id: u16) -> Lang {
    if id & 0x3FF == 0x1B {
        Lang::Sk
    } else {
        Lang::En
    }
}

/// Language of the Windows user interface.
pub fn system_lang() -> Lang {
    lang_from_langid(unsafe { crate::ffi::GetUserDefaultUILanguage() })
}

/// The `language` setting ("auto", "en", "sk"; anything else = auto) to a language.
pub fn resolve(setting: &str) -> Lang {
    match setting {
        "en" => Lang::En,
        "sk" => Lang::Sk,
        _ => system_lang(),
    }
}

/// A message of the engine for the window (translated there) and for log.txt (always English).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    ConfigCorrupt,
    ConfigUnreadable,
    GameOffLocked,
    GameOffIdle,
    GameOffIdleSlots,
    /// Details from the local services in English ("Ollama: refused").
    FreeVramFailed(String),
    FreeVramTimeout,
    SaveNoFolder,
    SaveNotLoaded,
    ConfigChanged,
    NotSaved(String),
    OtherToolNoPause,
    PauseUnderSlot,
    PauseNotAllowed,
    OtherToolNoEnd,
    EndOnlyOrphans,
    EndUnderSlot,
    EndFailed,
    NoDataFolder,
    /// Window class of the other priority tool.
    OtherTool(String),
    NoHooks,
    OtherInstance,
    /// File name of the rules.
    RulesUnreadable(String),
    RulesBroken(String),
    RulesSkipped(usize),
    JournalWrite(String),
    JournalUnreadable(String),
    JournalCorrupt,
    JournalSkipped(usize),
    /// A button was clicked in the observe mode (nothing is changed).
    ObserveOnly,
}

impl Msg {
    pub fn text(&self, lang: Lang) -> String {
        let t = |k: T| text(lang, k).to_string();
        match self {
            Msg::ConfigCorrupt => t(T::ErrConfigCorrupt),
            Msg::ConfigUnreadable => t(T::ErrConfigUnreadable),
            Msg::GameOffLocked => t(T::ErrGameOffLocked),
            Msg::GameOffIdle => t(T::ErrGameOffIdle),
            Msg::GameOffIdleSlots => t(T::ErrGameOffIdleSlots),
            Msg::FreeVramFailed(d) => tf(lang, T::ErrFreeVram, &[d]),
            Msg::FreeVramTimeout => t(T::ErrFreeVramTimeout),
            Msg::SaveNoFolder => t(T::ErrSaveNoFolder),
            Msg::SaveNotLoaded => t(T::ErrSaveNotLoaded),
            Msg::ConfigChanged => t(T::ConfigChanged),
            Msg::NotSaved(e) => tf(lang, T::NotSaved, &[e]),
            Msg::OtherToolNoPause => t(T::ErrOtherToolNoPause),
            Msg::PauseUnderSlot => t(T::ErrPauseUnderSlot),
            Msg::PauseNotAllowed => t(T::ErrPauseNotAllowed),
            Msg::OtherToolNoEnd => t(T::ErrOtherToolNoEnd),
            Msg::EndOnlyOrphans => t(T::ErrEndOnlyOrphans),
            Msg::EndUnderSlot => t(T::ErrEndUnderSlot),
            Msg::EndFailed => t(T::ErrEndFailed),
            Msg::NoDataFolder => t(T::ErrNoDataFolder),
            Msg::OtherTool(c) => tf(lang, T::OtherTool, &[c]),
            Msg::NoHooks => t(T::ErrNoHooks),
            Msg::OtherInstance => t(T::ErrOtherInstance),
            Msg::RulesUnreadable(f) => tf(lang, T::ErrRulesUnreadable, &[f]),
            Msg::RulesBroken(f) => tf(lang, T::RulesBroken, &[f]),
            Msg::RulesSkipped(n) => tf(lang, T::ErrRulesSkipped, &[&n.to_string()]),
            Msg::JournalWrite(e) => tf(lang, T::ErrJournalWrite, &[e]),
            Msg::JournalUnreadable(e) => tf(lang, T::ErrJournalUnreadable, &[e]),
            Msg::JournalCorrupt => t(T::ErrJournalCorrupt),
            Msg::JournalSkipped(n) => tf(lang, T::ErrJournalSkipped, &[&n.to_string()]),
            Msg::ObserveOnly => t(T::ObserveBanner),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<usize> {
        (0..4).filter(|i| s.contains(&format!("{{{i}}}"))).collect()
    }

    fn no_dashes(s: &str) -> bool {
        !s.contains('\u{2013}') && !s.contains('\u{2014}') && !s.contains(" - ")
    }

    #[test]
    fn every_key_has_both_languages() {
        for &k in ALL {
            let (en, sk) = (text(Lang::En, k), text(Lang::Sk, k));
            assert!(!en.trim().is_empty() && !sk.trim().is_empty(), "{k:?}");
            // English has no diacritics; only the name of the Slovak language is written in Slovak
            assert!(k == T::LangSk || en.is_ascii(), "English without diacritics: {k:?} {en}");
            assert_eq!(placeholders(en), placeholders(sk), "{k:?}");
            assert!(no_dashes(en) && no_dashes(sk), "no dashes: {k:?}");
            assert_eq!(en, en.trim(), "{k:?}");
            assert_eq!(sk, sk.trim(), "{k:?}");
        }
        assert_eq!(text(Lang::En, T::LangSk), "Slovenčina", "a language name stays in its own language");
    }

    #[test]
    fn all_lists_every_key_once() {
        for (i, a) in ALL.iter().enumerate() {
            assert!(!ALL[i + 1..].contains(a), "{a:?} twice");
        }
        assert!(ALL.len() > 100, "{}", ALL.len());
    }

    #[test]
    fn tips_fit_the_tray() {
        // NIF_TIP holds at most 127 UTF-16 units plus the terminating zero
        let long = "x".repeat(40);
        for k in [T::TipPresent, T::TipAway, T::TipGame, T::TipVram] {
            for lang in [Lang::En, Lang::Sk] {
                let t = tf(lang, k, &[&amount_of(lang, 11.9, 12.0)]);
                assert!(tf(lang, T::TipDemo, &[&t]).encode_utf16().count() <= 127, "{k:?}");
                assert!(tf(lang, T::TipObserve, &[&t]).encode_utf16().count() <= 127, "{k:?}");
                assert!(tf(lang, k, &[&long]).encode_utf16().count() <= 127, "{k:?}");
            }
        }
    }

    #[test]
    fn engine_messages_in_both_languages() {
        let all = [
            Msg::ConfigCorrupt,
            Msg::ConfigUnreadable,
            Msg::GameOffLocked,
            Msg::GameOffIdle,
            Msg::GameOffIdleSlots,
            Msg::FreeVramFailed("Ollama: refused".into()),
            Msg::FreeVramTimeout,
            Msg::SaveNoFolder,
            Msg::SaveNotLoaded,
            Msg::ConfigChanged,
            Msg::NotSaved("disk full".into()),
            Msg::OtherToolNoPause,
            Msg::PauseUnderSlot,
            Msg::PauseNotAllowed,
            Msg::OtherToolNoEnd,
            Msg::EndOnlyOrphans,
            Msg::EndUnderSlot,
            Msg::EndFailed,
            Msg::NoDataFolder,
            Msg::OtherTool("OtherPriorityTool".into()),
            Msg::NoHooks,
            Msg::OtherInstance,
            Msg::RulesUnreadable("rules.json".into()),
            Msg::RulesBroken("rules.json".into()),
            Msg::RulesSkipped(3),
            Msg::JournalWrite("denied".into()),
            Msg::JournalUnreadable("denied".into()),
            Msg::JournalCorrupt,
            Msg::JournalSkipped(2),
            Msg::ObserveOnly,
        ];
        for m in &all {
            let (en, sk) = (m.text(Lang::En), m.text(Lang::Sk));
            assert!(en.is_ascii() && !en.contains('{'), "{m:?}: {en}");
            assert!(!sk.contains('{') && en != sk, "{m:?}: {sk}");
        }
        assert_eq!(Msg::OtherTool("X".into()).text(Lang::En), "Another priority tool is running (X), yieldwren changes nothing.");
        assert_eq!(Msg::RulesSkipped(3).text(Lang::Sk), "Niektorým položkám v súbore pravidiel nerozumiem (počet 3), ostatné platia.");
    }

    fn row(id: &str, en: &str, sk: &str) -> crate::state::GroupRow {
        use crate::state::{GroupIcon, GroupRow, Name};
        GroupRow {
            id: id.into(),
            name: Name::new(en, sk),
            subtitle: String::new(),
            subtitle_count: 0,
            icon: GroupIcon::Other,
            ai: true,
            can_pause: true,
            can_free: false,
            paused_flag: false,
            freed: false,
            lowered_flag: false,
            processor: 1.0,
            gpu: 0.0,
            ram_bytes: 1 << 30,
            vram_bytes: 0,
            process_count: 1,
            can_end: false,
            end_ids: Vec::new(),
            under_slot_holder: false,
            yields_to_streaming: false,
        }
    }

    fn snap(mode: crate::state::Mode, groups: Vec<crate::state::GroupRow>) -> crate::state::Snapshot {
        crate::state::Snapshot {
            version: 1,
            mode,
            game_manual: false,
            vram_warning: false,
            vram_used: (6.2 * (1u64 << 30) as f64) as u64,
            vram_total: 8 << 30,
            vram_last: None,
            idle_s: 0,
            closing: false,
            observe: false,
            groups,
            config: crate::state::Settings { start_offer_answered: true, ..Default::default() },
            error: None,
            taken_slots: 0,
            media_transfer: false,
            whole_pc: Default::default(),
            hung_window: None,
        }
    }

    /// Slovak texts the window composes (the English ones are tested in window_logic; Slovak text lives only in this file).
    #[test]
    fn slovak_window_texts() {
        use crate::state::{GroupRow, Mode, Msg, Name};
        use crate::window_logic::*;
        const SK: Lang = Lang::Sk;
        let mut s = snap(Mode::Present, vec![]);
        assert_eq!(state_sentence(&s, SK), "Práca na pozadí beží pomalšie, naplno pôjde 5 minút po tom, čo odídeš od PC.");
        s.config.idle_minutes = 3;
        assert!(state_sentence(&s, SK).contains("pôjde 3 minúty po"));
        s.config.idle_minutes = 1;
        assert!(state_sentence(&s, SK).contains("pôjde 1 minútu po"));
        assert_eq!(tip_text(&s, SK, false), "yieldwren: Ty máš prednosť");
        assert_eq!(tip_text(&s, SK, true), "yieldwren (ukážka): Ty máš prednosť");
        assert_eq!(game_subtitle(&s, SK), "zapne sa sám pri hre cez celý monitor");
        s.config.game_auto = false;
        assert_eq!(game_subtitle(&s, SK), "zapneš ho týmto vypínačom");
        s.game_manual = true;
        assert_eq!(game_subtitle(&s, SK), "zapnutý ručne");
        s.mode = Mode::Away;
        s.game_manual = false;
        s.idle_s = 12 * 60 + 30;
        assert_eq!(state_sentence(&s, SK), "Si preč 12 minút, práca na pozadí ide naplno.");
        assert_eq!(tip_text(&s, SK, false), "yieldwren: AI naplno");
        let mut v: Vec<GroupRow> = (0..4).map(|i| GroupRow { lowered_flag: true, ..row(&format!("p{i}"), "X", "X") }).collect();
        v.push(GroupRow { freed: true, can_free: true, can_pause: false, ..row("model", "Local models", "Lokálne modely") });
        let mut h = snap(Mode::Game, v);
        h.taken_slots = 3;
        assert_eq!(state_sentence(&h, SK), "Hráš. Práca na pozadí beží na najnižšej priorite, ťažké príkazy čakajú a grafická pamäť je uvoľnená.");
        assert_eq!(tip_text(&h, SK, false), "yieldwren: hra, AI na najnižšej priorite");
        assert_eq!(game_subtitle(&h, SK), "zapol sa sám, hra beží cez celý monitor");
        h.taken_slots = 0;
        assert_eq!(state_sentence(&h, SK), "Hráš. Práca na pozadí beží na najnižšej priorite a grafická pamäť je uvoľnená.");
        h.groups.truncate(1);
        assert_eq!(state_sentence(&h, SK), "Hráš. Práca na pozadí beží na najnižšej priorite.");
        h.taken_slots = 2;
        assert_eq!(state_sentence(&h, SK), "Hráš. Práca na pozadí beží na najnižšej priorite a ťažké príkazy čakajú.");
        let mut a = snap(Mode::Away, vec![]);
        a.idle_s = 600;
        a.media_transfer = true;
        assert_eq!(state_sentence(&a, SK), "Si preč 10 minút, práca na pozadí ide naplno.");
        a.groups = vec![
            GroupRow { yields_to_streaming: true, ..row("a", "Jobs", "Dávky") },
            row("b", "Renders", "Rendery"),
            GroupRow { yields_to_streaming: true, ..row("c", "Server", "Server") },
        ];
        assert_eq!(state_sentence(&a, SK), "Si preč 10 minút, práca na pozadí ide naplno, len Dávky a Server ustúpia prenosu médií.");
        h.vram_warning = true;
        h.vram_used = (7.6 * (1u64 << 30) as f64) as u64;
        h.vram_last = Some(Name::same("ComfyUI"));
        assert_eq!(state_sentence(&h, SK), "Grafická pamäť je takmer plná, naposledy ju zabrala skupina ComfyUI.");
        assert_eq!(tip_text(&h, SK, false), "yieldwren: grafická pamäť 7,6 z 8 GB");
        let (heading, text) = vram_notice(&h, SK);
        assert_eq!(heading, "Grafická pamäť je takmer plná");
        assert_eq!(text, "7,6 z 8 GB, naposledy ju zabrala skupina ComfyUI. Je to len upozornenie, pamäť môžeš uvoľniť v okienku yieldwren.");
        let mut r = row("renders", "Renders", "Rendery");
        assert_eq!(bubble_text(&r, false, false, SK), "Pozastaviť: Rendery");
        assert_eq!(bubble_text(&r, false, true, SK), "Pozastaviť: Rendery (po hre sa samo obnoví)");
        r.paused_flag = true;
        assert_eq!(bubble_text(&r, false, false, SK), "Obnoviť: Rendery");
        assert_eq!(row_subtitle(&r, false, SK), "pozastavené");
        let m = GroupRow { can_pause: false, can_free: true, freed: true, ..row("model", "Local models", "Lokálne modely") };
        assert_eq!(row_subtitle(&m, true, SK), "uvoľnené z pamäte");
        let z = GroupRow { lowered_flag: true, ..row("renders", "Renders", "Rendery") };
        assert_eq!(row_subtitle(&z, true, SK), "najnižšia priorita");
        let op = GroupRow { can_end: true, can_pause: false, ai: false, ..row("orphans", "Orphaned", "Opustené") };
        assert_eq!(bubble_text(&op, false, false, SK), "Ukončiť opustené procesy");
        assert_eq!(bubble_text(&op, true, false, SK), "Klikni ešte raz a procesy sa ukončia");
        assert_eq!(waiting_heading(true, SK), "V pozadí, kým hráš");
        assert_eq!(waiting_heading(false, SK), "Pozastavené");
        let mut w = snap(Mode::Present, vec![]);
        w.hung_window = Some("game.exe".into());
        assert_eq!(whole_pc_subtitle(&w, SK), ("game.exe neodpovedá".to_string(), true));
        w.error = Some(Msg::OtherTool("X".into()));
        assert_eq!(header_text(&w, SK).0, "Beží iný nástroj na priority (X), yieldwren nič nemení.");
        assert_eq!(language_subtitle("sk", SK), "Slovenčina");
        assert_eq!(language_subtitle("auto", SK), "Automaticky (podľa Windows)");
    }

    /// The start with Windows setting and the offer use the same Slovak verb (a repeated action at every start).
    #[test]
    fn start_with_windows_uses_one_slovak_verb() {
        let verb = "Sp\u{FA}\u{161}\u{165}a\u{165}";
        assert!(text(Lang::Sk, T::SetStart).starts_with(verb), "{}", text(Lang::Sk, T::SetStart));
        assert!(text(Lang::Sk, T::StartOffer).starts_with(verb), "{}", text(Lang::Sk, T::StartOffer));
    }

    #[test]
    fn slovak_texts_call_groups_background_work_not_ai_workers() {
        // renders and builds are not AI and "You" is not a worker: the Slovak texts follow the English "background work"
        for t in [T::SentencePresent, T::SentenceAway, T::SentenceAwayStreaming, T::GameLowest, T::Groups, T::ErrPauseUnderSlot, T::ErrPauseNotAllowed] {
            let s = text(Lang::Sk, t);
            assert!(!s.contains("AI ") && !s.to_lowercase().contains("pracovn"), "{s}");
        }
        assert_eq!(text(Lang::Sk, T::Groups), "Skupiny");
    }

    #[test]
    fn langid() {
        assert_eq!(lang_from_langid(0x041B), Lang::Sk);
        assert_eq!(lang_from_langid(0x0409), Lang::En);
        assert_eq!(lang_from_langid(0x0405), Lang::En, "Czech falls back to English");
        assert_eq!(lang_from_langid(0x0407), Lang::En);
        assert_eq!(resolve("sk"), Lang::Sk);
        assert_eq!(resolve("en"), Lang::En);
        assert_eq!(resolve("auto"), system_lang());
        assert_eq!(resolve("xx"), system_lang(), "an unknown value is automatic");
    }

    #[test]
    fn numbers_and_plurals() {
        assert_eq!(percent(Lang::En, 27.4), "27%");
        assert_eq!(percent(Lang::Sk, 27.6), "28 %");
        assert_eq!(percent(Lang::Sk, -3.0), "0 %");
        assert_eq!(decimal(Lang::En, 37.25), "37.2");
        assert_eq!(decimal(Lang::Sk, 37.21), "37,2");
        assert_eq!(amount_of(Lang::En, 6.2, 8.0), "6.2 of 8 GB");
        assert_eq!(amount_of(Lang::Sk, 6.2, 7.5), "6,2 z 7,5 GB");
        assert_eq!(minutes(Lang::En, 1), "1 minute");
        assert_eq!(minutes(Lang::En, 12), "12 minutes");
        assert_eq!(minutes(Lang::Sk, 1), "1 minútu");
        assert_eq!(minutes(Lang::Sk, 3), "3 minúty");
        assert_eq!(minutes(Lang::Sk, 5), "5 minút");
        assert_eq!(processes(Lang::En, 2), "2 processes");
        assert_eq!(processes(Lang::Sk, 2), "2 procesy");
        assert_eq!(processes(Lang::Sk, 7), "7 procesov");
        assert_eq!(join_list(Lang::En, &["a", "b", "c"]), "a, b and c");
        assert_eq!(join_list(Lang::Sk, &["a", "b"]), "a a b");
        assert_eq!(join_list(Lang::Sk, &["a"]), "a");
        assert_eq!(builtin_group_name("renders"), Some(("Renders", "Rendery")));
        assert_eq!(builtin_group_name("xyz"), None);
    }
}
