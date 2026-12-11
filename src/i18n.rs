use std::borrow::Cow;

use crate::config::Language;

pub fn text(language: Language, english: &'static str) -> &'static str {
    if language == Language::English {
        return english;
    }

    match english {
        "Overview" => "Áttekintés",
        "Display layouts" => "Kijelző-elrendezések",
        "Game rules" => "Játékszabályok",
        "Fullscreen automation" => "Teljes képernyős automatizálás",
        "Settings" => "Beállítások",
        "Activity log" => "Eseménynapló",
        "Your display setup at a glance" => "A kijelzők beállításainak áttekintése",
        "Preview and switch saved monitor arrangements" => {
            "Mentett kijelző-elrendezések előnézete és alkalmazása"
        }
        "Choose what happens when each game starts" => {
            "A játékok indításakor végrehajtott műveletek beállítása"
        }
        "Control automatic monitor isolation" => "Automatikus kijelző-leválasztás beállítása",
        "Tune startup and detection behavior" => "Indítási és felismerési beállítások",
        "Recent actions and recovery messages" => "Legutóbbi műveletek és helyreállítási üzenetek",
        "MONITOR CONTROL" => "KIJELZŐVEZÉRLÉS",
        "WORKSPACE" => "MUNKATERÜLET",
        "PREFERENCES" => "BEÁLLÍTÁSOK",
        "Quit" => "Kilépés",
        "Open Sim Display" => "Sim Display megnyitása",
        "Restore displays" => "Kijelzők visszaállítása",
        "Enable all monitors / restore layout" => {
            "Összes kijelző engedélyezése / elrendezés visszaállítása"
        }
        "Set up your first display profile" => "Állítsd be az első kijelzőprofilt",
        "No Rust or command-line setup is needed. Start here:" => {
            "Nincs szükség Rustra vagy parancssorra. Kezdd itt:"
        }
        "1. Save your current desktop so you can restore it later." => {
            "1. Mentsd el az asztal jelenlegi elrendezését a későbbi visszaállításhoz."
        }
        "Capture desktop" => "Asztal elmentése",
        "2. Optionally create a three-screen game layout." => {
            "2. Opcionálisan készíts háromkijelzős játékprofilt."
        }
        "Create triple profile" => "Háromkijelzős profil készítése",
        "3. Add a game rule to switch layouts automatically." => {
            "3. Adj hozzá játékszabályt az elrendezések automatikus váltásához."
        }
        "Set up a game rule" => "Játékszabály beállítása",
        "CONNECTED DISPLAYS" => "CSATLAKOZTATOTT KIJELZŐK",
        "SAVED LAYOUTS" => "MENTETT ELRENDEZÉSEK",
        "GAME RULES" => "JÁTÉKSZABÁLYOK",
        "GAME WATCHER" => "JÁTÉKFIGYELŐ",
        "On" => "Be",
        "Off" => "Ki",
        "Current monitor arrangement" => "Jelenlegi kijelzőelrendezés",
        "Refresh" => "Frissítés",
        "Gold outline marks the primary display. Hover over a screen for details." => {
            "Az arany keret az elsődleges kijelzőt jelöli. További részletekért vidd fölé az egeret."
        }
        "Manage layouts" => "Elrendezések kezelése",
        "Configure game rules" => "Játékszabályok beállítása",
        "Some games may need administrator access." => {
            "Egyes játékokhoz rendszergazdai jogosultság szükséges."
        }
        "Not running as administrator." => "Az alkalmazás nem rendszergazdaként fut.",
        "Restart as administrator" => "Újraindítás rendszergazdaként",
        "Closing this window hides it in the system tray." => {
            "Az ablak bezárása a tálcára rejti az alkalmazást."
        }
        "General" => "Általános",
        "Language" => "Nyelv",
        "English" => "Angol",
        "Hungarian" => "Magyar",
        "Watch for games" => "Játékok figyelése",
        "Start hidden in the tray" => "Indítás rejtve a tálcán",
        "Start with Windows" => "Indítás a Windowszal",
        "process check every" => "folyamatellenőrzés",
        "   alt-tab delay" => "   Alt-Tab késleltetés",
        "   launch timeout" => "   indítási időkorlát",
        "When no enabled or active automation needs monitoring, process and focus polling is skipped. Active process checks run every {} ms; focus checks run only when needed." => {
            "Ha nincs aktív automatizálás, a folyamat- és fókuszellenőrzés szünetel. Az aktív folyamatellenőrzés {} ms-onként fut; a fókusz ellenőrzése csak szükség esetén történik."
        }
        "Automatic: fullscreen game -> other monitors off" => {
            "Automatikus: teljes képernyős játék → a többi kijelző kikapcsolása"
        }
        "Switch the other monitors off when a fullscreen game is detected" => {
            "A többi kijelző kikapcsolása teljes képernyős játék észlelésekor"
        }
        "must be fullscreen for" => "teljes képernyő legalább",
        "Bring the monitors back when I alt-tab away (and when the game closes)" => {
            "Kijelzők visszaállítása Alt-Tab használatakor és a játék bezárásakor"
        }
        "monitor to keep" => "Bekapcsolva maradó kijelző",
        "the monitor the game is on" => "a játék kijelzője",
        "Exceptions" => "Kivételek",
        "Add executable…" => "Végrehajtható fájl hozzáadása…",
        "No exceptions. Choose an executable to exclude fullscreen apps such as browsers or video players." => {
            "Nincsenek kivételek. Válassz ki egy böngészőt vagy videólejátszót a teljes képernyős automatizálás kihagyásához."
        }
        "Remove" => "Eltávolítás",
        "Connected displays" => "Csatlakoztatott kijelzők",
        "The preview preserves the relative position and size of each display." => {
            "Az előnézet megőrzi a kijelzők egymáshoz viszonyított helyzetét és méretét."
        }
        "Refresh displays" => "Kijelzők frissítése",
        "Monitors (live)" => "Kijelzők (élő adatok)",
        "Test: keep only this one" => "Teszt: csak ez maradjon bekapcsolva",
        "Use \"Enable all monitors / restore layout\" at the top to undo a test." => {
            "A teszt visszavonásához használd fent az „Összes kijelző engedélyezése / elrendezés visszaállítása” gombot."
        }
        "Profiles" => "Profilok",
        "No saved layouts yet. Capture your current arrangement below." => {
            "Még nincs mentett elrendezés. Lent elmentheted a jelenlegit."
        }
        "Apply now" => "Alkalmazás",
        "Delete" => "Törlés",
        "Confirm delete" => "Törlés megerősítése",
        "Cancel deletion" => "Törlés megszakítása",
        "Dismiss" => "Bezárás",
        "This profile is assigned to a game rule. Change that rule before deleting the profile." => {
            "Ehhez a profilhoz játékszabály tartozik. Törlés előtt módosítsd a játékszabályt."
        }
        "A profile with this name already exists. Confirm to replace it." => {
            "Már létezik ilyen nevű profil. A cseréhez erősítsd meg a műveletet."
        }
        "Confirm overwrite" => "Csere megerősítése",
        "Cancel overwrite" => "Csere megszakítása",
        "Save current as" => "Jelenlegi mentése más néven",
        "Capture current layout" => "Jelenlegi elrendezés mentése",
        "Triple profile" => "Háromkijelzős profil",
        "Create triple from current monitors" => "Háromkijelzős profil készítése",
        "Tip: capture 'desktop' first, while your normal layout is active, then create the triple." => {
            "Tipp: először mentsd el a szokásos elrendezést „desktop” néven, majd készítsd el a háromkijelzős profilt."
        }
        "Configured games" => "Beállított játékok",
        "Add a game rule" => "Játékszabály hozzáadása",
        "No game rules yet. Add one below to automate a game's display setup." => {
            "Még nincs játékszabály. Lent hozzáadhatsz egyet a kijelzők automatikus beállításához."
        }
        "Enabled" => "Engedélyezve",
        "Launch" => "Indítás",
        "Window now" => "Ablakbeállítás most",
        "Edit" => "Szerkesztés",
        "Game executable:" => "Játék végrehajtható fájlja:",
        "Browse…" => "Tallózás…",
        "profile" => "Profil",
        "(no layout change)" => "(nincs elrendezésváltás)",
        "launch target (optional):" => "Indítási cél (nem kötelező):",
        "   path to an exe/shortcut, or a link like steam://rungameid/266410" => {
            "   Végrehajtható fájl, parancsikon vagy hivatkozás, például steam://rungameid/266410"
        }
        "Choose the game executable above; the launch target is only needed for the Launch button." => {
            "Fent válaszd ki a játék fájlját; indítási cél csak az Indítás gombhoz kell."
        }
        "switch other monitors off" => "a többi kijelző kikapcsolása",
        "keep" => "Bekapcsolva marad",
        "primary monitor" => "Elsődleges kijelző",
        "restore when I alt-tab away" => "Visszaállítás Alt-Tab használatakor",
        "window" => "Ablak",
        "no window rule" => "nincs ablakbeállítás",
        "no layout change" => "nincs elrendezésváltás",
        "span all monitors" => "kiterjesztés az összes kijelzőre",
        "custom rect" => "egyéni téglalap",
        "borderless" => "Keret nélkül",
        "delay" => "Késleltetés",
        "Save rule" => "Szabály mentése",
        "Add rule" => "Szabály hozzáadása",
        "Cancel edit" => "Szerkesztés megszakítása",
        "Log" => "Napló",
        "No events have been recorded yet." => "Még nem történt naplózott esemény.",
        "No monitor layout available" => "Nem érhető el kijelzőelrendezés",
        "Display" => "Kijelző",
        "Position" => "Pozíció",
        "Scale" => "Méretezés",
        "Primary display" => "Elsődleges kijelző",
        "(monitor not connected)" => "(a kijelző nincs csatlakoztatva)",
        _ => english,
    }
}

pub fn status(language: Language, value: &str) -> Cow<'_, str> {
    if language == Language::English {
        return Cow::Borrowed(value);
    }
    if value == "idle" {
        return Cow::Borrowed("Készenlét");
    }
    for (prefix, translated) in [
        ("game running: ", "Játék fut: "),
        ("waiting for ", "Várakozás erre: "),
        ("fullscreen: ", "Teljes képernyő: "),
    ] {
        if let Some(name) = value.strip_prefix(prefix) {
            return Cow::Owned(format!("{translated}{name}"));
        }
    }
    if let Some(name) = value.strip_suffix(" in background") {
        return Cow::Owned(format!("{name} a háttérben"));
    }
    Cow::Borrowed(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_the_fallback_and_hungarian_labels_are_available() {
        assert_eq!(text(Language::English, "Settings"), "Settings");
        assert_eq!(text(Language::Hungarian, "Settings"), "Beállítások");
        assert_eq!(
            text(Language::Hungarian, "Open Sim Display"),
            "Sim Display megnyitása"
        );
        assert_eq!(
            text(Language::Hungarian, "no layout change"),
            "nincs elrendezésváltás"
        );
        assert_eq!(text(Language::Hungarian, "untranslated"), "untranslated");
        assert_eq!(status(Language::Hungarian, "idle"), "Készenlét");
        assert_eq!(
            status(Language::Hungarian, "game running: game.exe"),
            "Játék fut: game.exe"
        );
        assert_eq!(status(Language::English, "idle"), "idle");
    }
}
