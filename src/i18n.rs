use std::borrow::Cow;

use crate::config::Language;

pub fn text(language: Language, english: &'static str) -> &'static str {
    if language == Language::English {
        return english;
    }

    match english {
        "Configure display switching, monitor isolation, and optional window resizing for each game." => {
            "Játékok kijelzőváltásának, kijelző-leválasztásának és opcionális ablakátméretezésének beállítása."
        }
        "Move rule up" => "Szabály mozgatása fel",
        "Move rule down" => "Szabály mozgatása le",
        "Capture from running window" => "Méret beolvasása a futó ablakból",
        "Read the running game window's current position and size." => {
            "A futó játékablak jelenlegi pozíciójának és méretének beolvasása."
        }
        "Snap to monitor" => "Igazítás kijelzőhöz",
        "All monitors" => "Összes kijelző",
        "Emergency restore hotkey" => "Vészhelyzeti visszaállító gyorsbillentyű",
        "Global shortcut that immediately restores displays (e.g. Ctrl+Alt+Shift+R). Leave empty to disable." => {
            "Globális gyorsbillentyű a kijelzők azonnali visszaállításához (pl. Ctrl+Alt+Shift+R). Üresen hagyva letiltva."
        }
        "Apply hotkey" => "Gyorsbillentyű mentése",
        "Mixed resolution" => "Vegyes felbontás",
        "Max Hz per monitor" => "Max. Hz kijelzőnként",
        "Each monitor automatically uses its highest supported refresh rate at the chosen resolution." => {
            "Minden kijelző automatikusan a választott felbontáson támogatott legmagasabb képfrissítést használja."
        }
        "Set this monitor to its highest supported refresh rate at this resolution." => {
            "A kijelző beállítása az ezen a felbontáson támogatott legmagasabb képfrissítésre."
        }
        "Max" => "Max",
        "Center" => "Középső",
        "Sides" => "Oldalsók",
        "Check for updates on startup" => "Frissítések keresése indításkor",
        "Automatically install updates when idle" => "Frissítések automatikus telepítése tétlen állapotban",
        "Check for updates now" => "Frissítések keresése most",
        "Checking for updates..." => "Frissítések keresése...",
        "Downloading and verifying update..." => "Frissítés letöltése és ellenőrzése...",
        "Up to date" => "Naprakész",
        "Update available" => "Frissítés érhető el",
        "Update now" => "Frissítés most",
        "Exit the active game before installing updates." => {
            "Lépj ki az aktív játékból a frissítések telepítése előtt."
        }
        "Restoring display layout..." => "Kijelző-elrendezés visszaállítása...",
        "Updated to v{}" => "Frissítve erre a verzióra: v{}",
        "Invalid hotkey format. Use modifiers like Ctrl+Alt+Shift+R." => {
            "Érvénytelen gyorsbillentyű-formátum. Használj módosítókat, például: Ctrl+Alt+Shift+R."
        }
        "Overview" => "Áttekintés",
        "Display layouts" => "Kijelző-elrendezések",
        "Game rules" => "Játékszabályok",
        "Window sizing" => "Ablakméretezés",
        "Fullscreen automation" => "Teljes képernyős automatizálás",
        "Instant Replay" => "Azonnali visszajátszás",
        "Automatically turn NVIDIA Instant Replay on or off for selected games" => {
            "Az NVIDIA Azonnali visszajátszás automatikus be- vagy kikapcsolása a kiválasztott játékoknál"
        }
        "Enable NVIDIA Instant Replay automation" => {
            "NVIDIA Azonnali visszajátszás automatizálásának engedélyezése"
        }
        "Requires NVIDIA App v11.0.9.565+ with \"Allow AI agents to control the NVIDIA App\" enabled." => {
            "NVIDIA App v11.0.9.565+ szükséges bekapcsolt \"Allow AI agents to control the NVIDIA App\" opcióval."
        }
        "When a listed game launches" => "Listázott játék indításakor",
        "Turn ON for listed games" => "BEKAPCSOLÁS a listázott játékoknál",
        "Turn OFF for listed games" => "KIKAPCSOLÁS a listázott játékoknál",
        "When the game exits" => "Játékból való kilépéskor",
        "Turn ON" => "Bekapcsolás",
        "Turn OFF" => "Kikapcsolás",
        "Do nothing" => "Ne tegyen semmit",
        "Listed games" => "Listázott játékok",
        "No games added yet. Choose an executable to match." => {
            "Még nincs játék hozzáadva. Válassz ki egy futtatható fájlt."
        }
        "NVIDIA App status" => "NVIDIA App állapota",
        "Check status" => "Állapot ellenőrzése",
        "Turn ON now" => "Bekapcsolás most",
        "Turn OFF now" => "Kikapcsolás most",
        "Instant Replay: ON" => "Azonnali visszajátszás: BE",
        "Instant Replay: OFF" => "Azonnali visszajátszás: KI",
        "Instant Replay not checked yet." => "Az állapot még nincs ellenőrizve.",
        "Checking NVIDIA App..." => "NVIDIA App ellenőrzése...",
        "Settings" => "Beállítások",
        "Activity log" => "Eseménynapló",
        "Your display setup at a glance" => "A kijelzők beállításainak áttekintése",
        "Preview and switch saved monitor arrangements" => {
            "Mentett kijelző-elrendezések előnézete és alkalmazása"
        }
        "Choose what happens when each game starts" => {
            "A játékok indításakor végrehajtott műveletek beállítása"
        }
        "Window resizing" => "Ablak átméretezése",
        "Set up automatic and one-click window sizing profiles for games." => {
            "Játékablakok automatikus méretezésének és egykattintásos alkalmazásának beállítása."
        }
        "Window sizing profiles" => "Ablakméretezési profilok",
        "Set a game's window size and position, apply it automatically at game start, or resize a running game with one click." => {
            "Állítsd be a játékablak méretét és pozícióját, alkalmazd automatikusan indításkor, vagy méretezd át a futó játékot egy kattintással."
        }
        "No game rules yet. Add a window sizing profile to get started." => {
            "Még nincs játékszabály. Kezdésként adj hozzá egy ablakméretezési profilt."
        }
        "Window spans all monitors" => "Az ablak az összes kijelzőre kiterjed",
        "Custom window position and size" => "Egyéni ablakpozíció és -méret",
        "Borderless" => "Keret nélkül",
        "Windowed" => "Ablakos",
        "No window sizing saved" => "Nincs mentett ablakméretezés",
        "Edit window settings" => "Ablakbeállítások szerkesztése",
        "Set up window sizing" => "Ablakméretezés beállítása",
        "Add a window sizing profile" => "Ablakméretezési profil hozzáadása",
        "Disabled" => "Letiltva",
        "Set each game's window size and position here. Rules apply automatically at game start; Resize window now applies the saved rule to a running game." => {
            "Itt állíthatod be a játék ablakának méretét és pozícióját. A szabályok automatikusan érvényesülnek a játék indításakor; az Ablak átméretezése most gomb a futó játékra alkalmazza a mentett szabályt."
        }
        "Configure display and window behavior for games" => {
            "Játékok kijelző- és ablakviselkedésének beállítása"
        }
        "Control automatic monitor isolation" => "Automatikus kijelző-leválasztás beállítása",
        "When the game loses focus" => "Amikor a játék elveszíti a fókuszt",
        "Restore monitors when I Alt-Tab away" => "Kijelzők visszaállítása Alt-Tab használatakor",
        "Temporarily restore the previous display layout while the game is in the background." => {
            "Az előző kijelzőelrendezés ideiglenes visszaállítása, amíg a játék a háttérben fut."
        }
        "Keep monitors off until the game exits" => "Kijelzők kikapcsolva tartása a játék bezárásáig",
        "Alt-Tab will not restore displays. The previous layout is still restored automatically when the game exits." => {
            "Az Alt-Tab nem állítja vissza a kijelzőket. Az előző elrendezés a játék bezárásakor automatikusan visszaáll."
        }
        "Fullscreen game detection" => "Teljes képernyős játékok felismerése",
        "Detect all fullscreen apps" => "Minden teljes képernyős alkalmazás felismerése",
        "Any fullscreen app can trigger monitor isolation unless it is listed under Exceptions." => {
            "Bármely teljes képernyős alkalmazás kikapcsolhatja a többi kijelzőt, kivéve ha a Kivételek között szerepel."
        }
        "Detect selected executables only" => "Csak a kiválasztott programok felismerése",
        "Only selected executables can trigger isolation. Entries under Exceptions are still ignored." => {
            "Csak a kiválasztott programok kapcsolhatják ki a többi kijelzőt. A Kivételek között szereplő programok továbbra is figyelmen kívül maradnak."
        }
        "Selected games" => "Kiválasztott játékok",
        "Add game executable…" => "Játékfájl hozzáadása…",
        "No games selected yet. Add an executable to enable selected-game detection." => {
            "Még nincs kiválasztott játék. A kiválasztott játékok felismeréséhez adj hozzá egy végrehajtható fájlt."
        }
        "Remove this executable from selected-game detection." => {
            "A végrehajtható fájl eltávolítása a kiválasztott játékok közül."
        }
        "What should trigger fullscreen automation?" => {
            "Mi indítsa el a teljes képernyős automatizálást?"
        }
        "Every fullscreen app" => "Minden teljes képernyős alkalmazás",
        "Only games with rules I add" => "Csak az általam hozzáadott játékszabályok",
        "Only enabled games in the list below can trigger isolation. Entries under Exceptions are still ignored." => {
            "Csak az alábbi listában engedélyezett játékok kapcsolhatják ki a többi kijelzőt. A Kivételek listája továbbra is érvényes."
        }
        "Fullscreen game rules" => "Teljes képernyős játékszabályok",
        "Add game rule…" => "Játékszabály hozzáadása…",
        "Choose a game's executable and add it to the fullscreen detection rules." => {
            "Válaszd ki a játék végrehajtható fájlját a teljes képernyős felismerési szabályhoz."
        }
        "Only checked games can trigger fullscreen monitor switching. You can turn rules off without deleting them." => {
            "Csak a bejelölt játékok válthatják át a kijelzőket. A szabályokat törlés nélkül is kikapcsolhatod."
        }
        "No fullscreen game rules yet. Add a game rule to get started." => {
            "Még nincs teljes képernyős játékszabály. Kezdésként adj hozzá egyet."
        }
        "Note: rules on the Game rules page are separate from fullscreen game rules." => {
            "Megjegyzés: a Játékszabályok oldalon felvett szabályok különállnak a teljes képernyős játékszabályoktól."
        }
        "All fullscreen game rules are disabled." => {
            "Minden teljes képernyős játékszabály le van tiltva."
        }
        "Enable or disable this game's fullscreen detection rule." => {
            "A játék teljes képernyős felismerési szabályának engedélyezése vagy letiltása."
        }
        "Remove rule" => "Szabály eltávolítása",
        "Remove this game's fullscreen detection rule." => {
            "A játék teljes képernyős felismerési szabályának eltávolítása."
        }
        "Convert to game rule" => "Átalakítás játékszabállyá",
        "Tune startup and detection behavior" => "Indítási és felismerési beállítások",
        "Recent actions and recovery messages" => "Legutóbbi műveletek és helyreállítási üzenetek",
        "MONITOR CONTROL" => "KIJELZŐVEZÉRLÉS",
        "WORKSPACE" => "MUNKATERÜLET",
        "EXTRAS" => "EXTRÁK",
        "PREFERENCES" => "BEÁLLÍTÁSOK",
        "Quit" => "Kilépés",
        "Open Sim Display" => "Sim Display megnyitása",
        "Restore displays" => "Kijelzők visszaállítása",
        "Restore the layout saved before the last automatic display change." => {
            "A legutóbbi automatikus kijelzőváltás előtt mentett elrendezés visszaállítása."
        }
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
        "Set up fullscreen automation" => "Teljes képernyős automatizálás beállítása",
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
        "Monitor configured games and fullscreen apps for automatic actions." => {
            "Beállított játékok és teljes képernyős alkalmazások figyelése az automatikus műveletekhez."
        }
        "Start hidden in the tray" => "Indítás rejtve a tálcán",
        "Start with the main window hidden; the tray icon remains available." => {
            "Indítás a főablak elrejtésével; a tálcaikon továbbra is elérhető."
        }
        "Start with Windows" => "Indítás a Windowszal",
        "Register Sim Display to start automatically when you sign in." => {
            "A Sim Display automatikus indítása a Windowsba való bejelentkezéskor."
        }
        "process check every" => "folyamatellenőrzés",
        "How often active automation checks whether configured processes are running." => {
            "Milyen gyakran ellenőrizze az aktív automatizálás a beállított folyamatok futását."
        }
        "Lower values detect games sooner but perform process checks more often." => {
            "Az alacsonyabb érték gyorsabban észleli a játékokat, de gyakrabban ellenőrzi a folyamatokat."
        }
        "   alt-tab delay" => "   Alt-Tab késleltetés",
        "Wait this long after focus changes before restoring or reapplying a layout." => {
            "Ennyi várakozás a fókuszváltás után az elrendezés visszaállítása vagy újbóli alkalmazása előtt."
        }
        "Use 0 for immediate switching; higher values ignore brief focus changes." => {
            "Az azonnali váltáshoz állítsd 0-ra; a magasabb értékek figyelmen kívül hagyják a rövid fókuszváltásokat."
        }
        "   launch timeout" => "   indítási időkorlát",
        "How long to wait for a game started with Launch before giving up and restoring displays." => {
            "Mennyi ideig várjon az Indítás gombbal elindított játékra, mielőtt feladja és visszaállítja a kijelzőket."
        }
        "Increase this for games or launchers that take longer to start." => {
            "Növeld meg, ha a játék vagy az indítóprogram lassan indul el."
        }
        "When no enabled or active automation needs monitoring, process and focus polling is skipped. Active process checks run every {} ms; focus checks run only when needed." => {
            "Ha nincs aktív automatizálás, a folyamat- és fókuszellenőrzés szünetel. Az aktív folyamatellenőrzés {} ms-onként fut; a fókusz ellenőrzése csak szükség esetén történik."
        }
        "Automatic: fullscreen game -> other monitors off" => {
            "Automatikus: teljes képernyős játék -> a többi kijelző kikapcsolása"
        }
        "Switch the other monitors off when a fullscreen game is detected" => {
            "A többi kijelző kikapcsolása teljes képernyős játék észlelésekor"
        }
        "Automatically disable other monitors while a fullscreen app is active." => {
            "A többi kijelző automatikus kikapcsolása, amíg egy alkalmazás teljes képernyőn fut."
        }
        "must be fullscreen for" => "teljes képernyő legalább",
        "Require a fullscreen window to remain detected before switching monitors." => {
            "A kijelzőváltás előtt a teljes képernyős ablaknak ennyi ideig észlelhetőnek kell maradnia."
        }
        "A longer wait avoids reacting to brief fullscreen menus or videos." => {
            "A hosszabb várakozás elkerüli a rövid ideig teljes képernyős menükre vagy videókra való reagálást."
        }
        "Bring the monitors back when I alt-tab away (and when the game closes)" => {
            "Kijelzők visszaállítása Alt-Tab használatakor és a játék bezárásakor"
        }
        "Restore the previous monitor layout when fullscreen activity ends or loses focus." => {
            "Az előző kijelzőelrendezés visszaállítása, amikor a teljes képernyős tevékenység véget ér vagy elveszíti a fókuszt."
        }
        "monitor to keep" => "Bekapcsolva maradó kijelző",
        "the monitor the game is on" => "a játék kijelzője",
        "Exceptions" => "Kivételek",
        "Add executable…" => "Végrehajtható fájl hozzáadása…",
        "Choose an app that should never trigger fullscreen automation." => {
            "Válassz olyan alkalmazást, amely soha ne indítsa el a teljes képernyős automatizálást."
        }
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
        "Switch the connected monitors to this saved layout." => {
            "A csatlakoztatott kijelzők átállítása erre a mentett elrendezésre."
        }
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
        "Enable or disable this game's automatic display and window actions." => {
            "A játék automatikus kijelző- és ablakműveleteinek engedélyezése vagy letiltása."
        }
        "Launch" => "Indítás",
        "Switch the configured displays, then start this game's launch target." => {
            "A kijelzők beállítása után elindítja a játékhoz megadott célt."
        }
        "Window now" => "Ablakbeállítás most",
        "Resize window now" => "Ablak átméretezése most",
        "Apply this game's saved size, position, and borderless settings immediately." => {
            "A játék mentett méretének, pozíciójának és keret nélküli beállításának azonnali alkalmazása."
        }
        "Edit" => "Szerkesztés",
        "Load this game rule into the editor so you can change and save it." => {
            "A játékszabály betöltése a szerkesztőbe módosításhoz és mentéshez."
        }
        "Remove this game's automatic display and window rule." => {
            "A játék automatikus kijelző- és ablakbeállítási szabályának eltávolítása."
        }
        "Game executable:" => "Játék végrehajtható fájlja:",
        "Windows applications" => "Windows-alkalmazások",
        "Choose an executable file for this game." => {
            "Válaszd ki ehhez a játékhoz a végrehajtható fájlt."
        }
        "Choose a launch target file." => "Válaszd ki az indítási cél fájlját.",
        "Choose the game's .exe. Sim Display matches its running process by executable name." => {
            "Válaszd ki a játék .exe fájlját. A Sim Display a futó folyamatot a fájlnév alapján keresi."
        }
        "The selected executable name is used to find the running game window." => {
            "A kiválasztott végrehajtható fájl neve alapján keresi meg a futó játék ablakát."
        }
        "Browse…" => "Tallózás…",
        "profile" => "Profil",
        "(no layout change)" => "(nincs elrendezésváltás)",
        "launch target (optional):" => "Indítási cél (nem kötelező):",
        "Optional executable, shortcut, or Steam URL used by the Launch button." => {
            "Az Indítás gombhoz használható opcionális végrehajtható fájl, parancsikon vagy Steam-hivatkozás."
        }
        "Leave empty if you only want automatic detection and window resizing." => {
            "Hagyd üresen, ha csak az automatikus felismerést és ablakátméretezést szeretnéd."
        }
        "   path to an exe/shortcut, or a link like steam://rungameid/266410" => {
            "   Végrehajtható fájl, parancsikon vagy hivatkozás, például steam://rungameid/266410"
        }
        "Choose the game executable above; the launch target is only needed for the Launch button." => {
            "Fent válaszd ki a játék fájlját; indítási cél csak az Indítás gombhoz kell."
        }
        "switch other monitors off" => "a többi kijelző kikapcsolása",
        "Turn off every monitor except the selected one while this game is running." => {
            "A kiválasztott kijelző kivételével az összes kikapcsolása a játék futása alatt."
        }
        "Restore the saved monitor layout when this game exits." => {
            "A mentett kijelzőelrendezés visszaállítása a játék bezárásakor."
        }
        "restore when game exits" => "Visszaállítás a játék bezárásakor",
        "keep" => "Bekapcsolva marad",
        "primary monitor" => "Elsődleges kijelző",
        "restore when I alt-tab away" => "Visszaállítás Alt-Tab használatakor",
        "Restore the previous layout after focus leaves this game." => {
            "Az előző elrendezés visszaállítása, miután a játék elveszíti a fókuszt."
        }
        "window" => "Ablak",
        "no window rule" => "nincs ablakbeállítás",
        "no layout change" => "nincs elrendezésváltás",
        "span all monitors" => "kiterjesztés az összes kijelzőre",
        "custom rect" => "egyéni téglalap",
        "borderless" => "Keret nélkül",
        "Remove the title bar and window borders before applying the size and position." => {
            "A méret és pozíció alkalmazása előtt eltávolítja a címsort és az ablakkeretet."
        }
        "delay" => "Késleltetés",
        "Wait after detecting the game before resizing. Keep at 0 for immediate resizing; increase only if the game creates its window late." => {
            "Várakozás a játék észlelése után az átméretezés előtt. Az azonnali átméretezéshez hagyd 0-n; csak akkor növeld, ha a játék későn hozza létre az ablakát."
        }
        "New rules default to 0 ms. A longer delay can help games whose window is not ready immediately." => {
            "Az új szabályok alapértelmezése 0 ms. A hosszabb várakozás segíthet, ha a játék ablaka nem készül el azonnal."
        }
        "Window width and height must be positive, and the position plus size must fit the supported coordinate range." => {
            "Az ablak szélességének és magasságának pozitívnak kell lennie, a pozíciónak és méretnek pedig a támogatott tartományba kell esnie."
        }
        "Width" => "Szélesség",
        "Height" => "Magasság",
        "Coordinates use Windows desktop pixels; negative positions are valid for monitors left of or above the primary display." => {
            "A koordináták a Windows asztal képpontjait használják; a negatív pozíció érvényes a fő kijelzőtől balra vagy fölötte lévő monitorokon."
        }
        "Save this game's display automation and optional window-resize profile." => {
            "A játék kijelző-automatizálásának és opcionális ablakméretezési profiljának mentése."
        }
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
        "Advanced rule options" => "Speciális szabálybeállítások",
        "Match exact executable path" => "Pontos fájlelérési út egyeztetése",
        "Window title contains (optional)" => "Ablakcím tartalmazza (nem kötelező)",
        "Launch arguments (optional)" => "Indítási paraméterek (nem kötelező)",
        "Pre-launch command (optional)" => "Indítás előtti parancs (nem kötelező)",
        "Post-exit command (optional)" => "Kilépés utáni parancs (nem kötelező)",
        "Enforce window placement for" => "Ablakpozíció fenntartása eddig",
        "HDR override" => "HDR felülbírálás",
        "Unchanged" => "Változatlan",
        "Force On" => "Bekapcsolva",
        "Force Off" => "Kikapcsolva",
        "Could not reach background engine." => "A háttérmotor nem érhető el.",
        "Reconnecting to background engine..." => "Újracsatlakozás a háttérmotorhoz...",
        "Confirm layout" => "Elrendezés megerősítése",
        "Revert now" => "Visszaállítás most",
        "Profile unconfirmed — confirm to keep this layout:" => {
            "Nem megerősített profil – erősítsd meg az elrendezés megtartásához:"
        }
        "Backup & diagnostics" => "Mentés és diagnosztika",
        "Open data folder" => "Adatmappa megnyitása",
        "Open %APPDATA%\\sim-display in File Explorer." => {
            "A %APPDATA%\\sim-display mappa megnyitása a Fájlkezelőben."
        }
        "Export config" => "Konfiguráció exportálása",
        "Save a backup copy of your profiles, rules, and settings as JSON." => {
            "Biztonsági másolat mentése a profilokról, szabályokról és beállításokról JSON formátumban."
        }
        "Import config" => "Konfiguráció importálása",
        "Load and validate a previously exported JSON configuration file." => {
            "Korábban exportált JSON konfigurációs fájl betöltése és ellenőrzése."
        }
        "Copy diagnostics" => "Diagnosztika másolása",
        "Copy a privacy-safe summary of your displays, settings, and recent log entries for troubleshooting." => {
            "Adatvédelmi szempontból biztonságos összefoglaló másolása a kijelzőkről, beállításokról és legutóbbi naplóbejegyzésekről hibakereséshez."
        }
        "Configuration exported." => "Konfiguráció exportálva.",
        "Configuration imported." => "Konfiguráció importálva.",
        "Diagnostics copied to clipboard." => "Diagnosztika a vágólapra másolva.",
        "Export failed: " => "Az exportálás sikertelen: ",
        "Import failed: " => "Az importálás sikertelen: ",
        "Could not open folder: " => "A mappa megnyitása sikertelen: ",
        "Use \"Restore displays\" at the top to undo a test." => {
            "Használd felül a \"Kijelzők visszaállítása\" gombot a teszt visszavonásához."
        }
        "NVIDIA Surround & EDID Timing Matcher" => {
            "NVIDIA Surround és EDID időzítés-illesztő"
        }
        "Matches EDID sync polarities across mixed monitors so NVIDIA Surround + G-Sync can run at full refresh rate (e.g. 5760x1080 @ 240 Hz)." => {
            "Összehangolja a különböző monitorok EDID szinkron-polaritását, hogy az NVIDIA Surround + G-Sync teljes képfrissítéssel (pl. 5760x1080 @ 240 Hz) futhasson."
        }
        "NVIDIA driver not detected (nvapi64.dll unavailable)." => {
            "Nem található NVIDIA meghajtó (nvapi64.dll nem elérhető)."
        }
        "Per-monitor" => "Monitoronként",
        "Bezel" => "Káva",
        "Check EDID timings" => "EDID időzítések ellenőrzése",
        "Match EDID timings" => "EDID időzítések illesztése",
        "Write reversible Windows EDID_OVERRIDE entries so all connected monitors advertise identical timing & sync polarity at the target resolution and Hz, then restart the display adapter." => {
            "Visszafordítható Windows EDID_OVERRIDE bejegyzéseket ír, hogy minden monitor azonos időzítést és szinkron-polaritást hirdessen a cél felbontáson és Hz-en, majd újraindítja a videokártya-meghajtót."
        }
        "Reset EDID overrides" => "EDID felülírások törlése",
        "Remove all Windows EDID_OVERRIDE entries from connected monitors and restart the display adapter." => {
            "Eltávolítja az összes Windows EDID_OVERRIDE bejegyzést a csatlakoztatott monitorokról, és újraindítja a videokártya-meghajtót."
        }
        "Enable Surround now" => "Surround bekapcsolása most",
        "Exit Surround / Restore" => "Kilépés a Surroundból / Visszaállítás",
        "EDID override changes still require administrator access." => {
            "Az EDID-felülírások módosításához továbbra is rendszergazdai jogosultság szükséges."
        }
        "Set up the elevated scaling helper once to enable Surround without running Sim Display as administrator." => {
            "Állítsd be egyszer az emelt jogosultságú méretezési segédprogramot, hogy a Surround a Sim Display rendszergazdaként való futtatása nélkül is használható legyen."
        }
        "After setup, the helper runs only for scaling capture or restore—not in the background or during gameplay." => {
            "A segédprogram beállítás után csak a méretezési állapot mentésekor vagy visszaállításakor fut; nem fut a háttérben és játék közben sem."
        }
        "Set up once" => "Egyszeri beállítás",
        "Approve the one-time Windows administrator prompt." => {
            "Fogadd el az egyszeri Windows-rendszergazdai kérést."
        }
        "Automatic scaling recovery is set up." => {
            "Az automatikus méretezés-visszaállítás be van állítva."
        }
        "Automatic scaling recovery setup did not complete." => {
            "Az automatikus méretezés-visszaállítás beállítása nem fejeződött be."
        }
        "All monitors match — ready for NVIDIA Surround!" => {
            "Minden monitor illeszkedik – kész az NVIDIA Surroundra!"
        }
        "No connected monitor advertises this resolution & Hz in its EDID." => {
            "Egyik csatlakoztatott monitor EDID-je sem tartalmazza ezt a felbontást és Hz-et."
        }
        "Matched" => "Illeszkedik",
        "EDID override active" => "EDID felülírás aktív",
        "Missing timing (can be added via EDID override)" => {
            "Hiányzó időzítés (EDID felülírással hozzáadható)"
        }
        "EDID timings matched and display adapter restarted." => {
            "Az EDID időzítések illesztve és a videokártya-meghajtó újraindítva."
        }
        "All monitors already had matching EDID timings." => {
            "Minden monitor EDID időzítése már illeszkedett."
        }
        "EDID overrides removed and display adapter restarted." => {
            "Az EDID felülírások törölve és a videokártya-meghajtó újraindítva."
        }
        "No EDID overrides were present." => "Nem volt aktív EDID felülírás.",
        "Use NVIDIA Surround (enables G-Sync across triples)" => {
            "NVIDIA Surround használata (G-Sync engedélyezése 3 monitoron)"
        }
        "Merge connected monitors into one logical NVIDIA Surround display while this game runs so G-Sync stays active, then exit Surround and restore your desktop when the game closes." => {
            "A játék futása alatt egyetlen NVIDIA Surround kijelzővé egyesíti a monitorokat, hogy a G-Sync aktív maradjon, majd kilépéskor visszaállítja az asztalt."
        }
        "Alt-Tab restore is disabled in NVIDIA Surround mode." => {
            "Az Alt-Tab visszaállítás ki van kapcsolva NVIDIA Surround módban."
        }
        "Update check failed" => "A frissítés ellenőrzése sikertelen",
        "Update failed" => "A frissítés sikertelen",
        "Update failed: " => "A frissítés sikertelen: ",
        "Update check failed: " => "A frissítés ellenőrzése sikertelen: ",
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
    if value == "NVIDIA Surround active" {
        return Cow::Borrowed("NVIDIA Surround aktív");
    }
    if let Some(name) = value
        .strip_prefix("waiting for ")
        .and_then(|value| value.strip_suffix(" focus"))
    {
        return Cow::Owned(format!("Várakozás a fókuszra: {name}"));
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
    if let Some(name) = value.strip_suffix(" paused") {
        return Cow::Owned(format!("{name} szüneteltetve"));
    }
    if let Some(name) = value.strip_suffix(" (display switch failed)") {
        return Cow::Owned(format!("{name} (sikertelen kijelzőváltás)"));
    }
    if let Some(name) = value.strip_suffix(" (profile timed out)") {
        return Cow::Owned(format!("{name} (a profil megerősítése lejárt)"));
    }
    if let Some(name) = value.strip_suffix(" (restore pending)") {
        return Cow::Owned(format!("{name} (visszaállítás függőben)"));
    }
    if value == "restore failed" {
        return Cow::Borrowed("A visszaállítás nem sikerült");
    }
    Cow::Borrowed(value)
}

pub fn log_line(language: Language, value: &str) -> Cow<'_, str> {
    if language == Language::English {
        return Cow::Borrowed(value);
    }

    let Some((timestamp, message)) = value.split_once("  ") else {
        return Cow::Borrowed(value);
    };
    let fixed = [
        (
            "restoring previous layout...",
            "Előző elrendezés visszaállítása...",
        ),
        ("previous layout restored", "Előző elrendezés visszaállítva"),
        (
            "detected misplaced primary taskbar; restarted Windows Explorer",
            "Rossz szélre helyezett fő tálca észlelve; a Windows Fájlkezelő újraindítva",
        ),
        (
            "deferring recovery until next startup (system shutting down)",
            "Helyreállítás elhalasztva a következő indításig (a rendszer leáll)",
        ),
        (
            "automatic NVIDIA scaling helper did not finish; scaling recovery will retry after reboot or next restore",
            "Az automatikus NVIDIA méretezési segéd nem fejeződött be; a helyreállítás újraindítás után vagy a következő visszaállításkor újrapróbálkozik",
        ),
        (
            "previous layout restored, but NVIDIA scaling recovery is incomplete; recovery state retained",
            "Az előző elrendezés visszaállt, de az NVIDIA méretezés helyreállítása nem teljes; a helyreállítási állapot megmaradt",
        ),
        ("other monitors switched off", "A többi kijelző kikapcsolva"),
        ("revert.json unreadable", "A revert.json fájl nem olvasható"),
        (
            "no saved layout - switching all monitors on",
            "Nincs mentett elrendezés – minden kijelző bekapcsolása",
        ),
        ("all monitors on", "Minden kijelző bekapcsolva"),
        ("exiting NVIDIA Surround...", "Kilépés az NVIDIA Surroundból..."),
        ("NVIDIA Surround disabled", "NVIDIA Surround kikapcsolva"),
        (
            "restored NVIDIA Display/GPU scaling selection from the pre-Surround snapshot",
            "Az NVIDIA kijelző/GPU méretezési beállítása visszaállítva a Surround előtti mentésből",
        ),
        ("window rule applied", "Ablakszabály alkalmazva"),
        (
            "no window found for that process yet",
            "A folyamathoz még nem található ablak",
        ),
        (
            "gave up: no game window found",
            "Feladva: nem található játékablak",
        ),
        (
            "fullscreen game closed",
            "A teljes képernyős játék bezárult",
        ),
        (
            "left the fullscreen game - monitors back on",
            "Kilépés a teljes képernyős játékból – a kijelzők visszaállítva",
        ),
        (
            "will start with Windows as administrator (no UAC prompt)",
            "Rendszergazdaként indul a Windowszal (UAC-kérés nélkül)",
        ),
        (
            "will start with Windows (normal user; restart as admin and re-tick for admin start)",
            "Normál felhasználóként indul a Windowszal; rendszergazdai indításhoz rendszergazdaként indítsd újra, majd jelöld be ismét",
        ),
        (
            "will start with Windows without administrator rights; install with the setup program to enable administrator startup",
            "Rendszergazdai jogok nélkül indul a Windowszal; a rendszergazdai indításhoz telepítsd a telepítőprogrammal",
        ),
        (
            "removed the administrator startup task because its program folder is not protected; install with the setup program to enable it again",
            "A rendszergazdai indítási feladat törölve, mert a program mappája nem védett; a visszakapcsoláshoz telepítsd a telepítőprogrammal",
        ),
        (
            "start with Windows disabled",
            "A Windowszal való indítás kikapcsolva",
        ),
        ("NVIDIA Surround enabled", "NVIDIA Surround bekapcsolva"),
        (
            "an enabled game is still running; keeping the NVIDIA scaling recovery snapshot",
            "Egy engedélyezett játék még fut; az NVIDIA méretezési mentés megőrzése",
        ),
        (
            "found a saved layout from a previous session, restoring",
            "Korábbi munkamenetből mentett elrendezés található – visszaállítás",
        ),
        (
            "found an NVIDIA scaling recovery snapshot from a previous session",
            "Korábbi munkamenetből származó NVIDIA méretezési mentés található",
        ),
        ("only one monitor is active", "Csak egy kijelző aktív"),
        (
            "profile confirmation timed out - reverting layout",
            "A profil megerősítése lejárt – elrendezés visszaállítása",
        ),
        (
            "profile unconfirmed - reverting in 15 s unless confirmed",
            "A profil nincs megerősítve – 15 mp múlva visszaállítás, ha nem erősíted meg",
        ),
        (
            "reloaded config.json after external change",
            "A config.json külső módosítás után újratöltve",
        ),
        (
            "fullscreen game found but its monitor could not be identified",
            "Teljes képernyős játék észlelve, de a kijelzője nem azonosítható",
        ),
        (
            "cannot launch rule: background watcher is disabled",
            "A szabály nem indítható: a háttérfigyelő ki van kapcsolva",
        ),
        (
            "existing revert.json is unreadable; refusing to change the display layout",
            "A meglévő revert.json olvashatatlan; a kijelzőelrendezés módosítása megtagadva",
        ),
        (
            "NVIDIA scaling mode is still stuck after restoring the saved scaling state and restarting the adapter",
            "Az NVIDIA méretezési mód továbbra is beragadt a mentett állapot visszaállítása és a videokártya újraindítása után",
        ),
        (
            "restarting display adapter to clear stuck GPU scaling ...",
            "Videokártya újraindítása a beragadt GPU-méretezés feloldásához...",
        ),
        (
            "restored NVIDIA display scaling mode",
            "NVIDIA kijelzőméretezési mód visszaállítva",
        ),
        (
            "restored NVIDIA display scaling mode (after adapter restart)",
            "NVIDIA kijelzőméretezési mód visszaállítva (a videokártya újraindítása után)",
        ),
        (
            "scaling stuck on GPU; run elevated so Sim Display can restart the display adapter",
            "A méretezés GPU-módban maradt; indítsd rendszergazdaként, hogy a Sim Display újraindíthassa a videokártyát",
        ),
        (
            "timed out waiting for displays to stabilize after adapter restart; retrying scaling restore",
            "Időtúllépés a kijelzők stabilizálódásakor a videokártya újraindítása után; méretezés visszaállításának újrapróbálása",
        ),
    ];
    let translated = fixed
        .iter()
        .find_map(|(english, hungarian)| (message == *english).then(|| (*hungarian).to_string()))
        .or_else(|| {
            if let Some(exe) = message
                .strip_prefix("could not find ")
                .and_then(|value| value.strip_suffix(" process"))
            {
                return Some(format!("Nem található a folyamat: {exe}"));
            }
            if let Some(exe) = message
                .strip_prefix("launching ")
                .and_then(|value| value.strip_suffix(": switching displays first"))
            {
                return Some(format!("Kijelzőváltás a játék indítása előtt: {exe}"));
            }
            if let Some(exe) = message.strip_suffix(" lost focus - restoring layout") {
                return Some(format!("{exe} elvesztette a fókuszt – elrendezés visszaállítása"));
            }
            if let Some(exe) = message.strip_suffix(" has focus again - switching display") {
                return Some(format!("{exe} ismét fókuszban – kijelzőváltás"));
            }
            if let Some(profile) = message
                .strip_prefix("profile '")
                .and_then(|value| value.strip_suffix("' does not exist"))
            {
                return Some(format!("Nem létezik ez a profil: „{profile}”"));
            }
            if let Some(profile) = message
                .strip_prefix('\'')
                .and_then(|value| value.strip_suffix("' was already active"))
            {
                return Some(format!("A „{profile}” profil már aktív"));
            }
            if let Some(exe) = message
                .strip_prefix("rule ")
                .and_then(|value| value.strip_suffix(" has no launch target"))
            {
                return Some(format!("A(z) {exe} szabályhoz nincs indítási cél"));
            }
            if let Some(exe) = message
                .strip_prefix("rule ")
                .and_then(|value| value.strip_suffix(" has no window rule"))
            {
                return Some(format!("Nincs ablakbeállítás ehhez: {exe}"));
            }
            for (suffix, translated) in [
                (" is already running", "már fut"),
                (" is not running", "nem fut"),
                (" exited", "bezárult"),
                (" did not start in time", "nem indult el időben"),
            ] {
                if let Some(exe) = message.strip_suffix(suffix) {
                    return Some(format!("{exe} {translated}"));
                }
            }
            if let Some(delay) = message.strip_prefix("engine crashed - restarting in ") {
                return Some(format!("A motor összeomlott – újraindítás {delay} múlva"));
            }
            if let Some(info) = message
                .strip_prefix("enabling NVIDIA Surround (")
                .and_then(|value| value.strip_suffix(" per monitor)..."))
            {
                return Some(format!("NVIDIA Surround bekapcsolása ({info} kijelzőnként)..."));
            }
            if let Some(info) = message
                .strip_prefix("enabled NVIDIA Surround (")
                .and_then(|value| value.strip_suffix(" per monitor)"))
            {
                return Some(format!("NVIDIA Surround bekapcsolva ({info} kijelzőnként)"));
            }
            if let Some(name) = message
                .strip_prefix("confirmed '")
                .and_then(|value| value.strip_suffix('\''))
            {
                return Some(format!("Megerősítve: „{name}”"));
            }
            if let Some(exe) = message
                .strip_prefix("automatic display changes for ")
                .and_then(|value| value.strip_suffix(" paused until it exits"))
            {
                return Some(format!(
                    "A(z) {exe} automatikus kijelzőváltásai szüneteltetve a bezárásig"
                ));
            }
            if let Some(exe) = message
                .strip_prefix("fullscreen game detected: ")
                .and_then(|value| value.strip_suffix(" - switching other monitors off"))
            {
                return Some(format!(
                    "Teljes képernyős játék észlelve: {exe} – többi kijelző kikapcsolása"
                ));
            }
            if let Some(exe) = message
                .strip_prefix("launch aborted for ")
                .and_then(|value| value.strip_suffix(": background watcher is disabled"))
            {
                return Some(format!(
                    "Indítás megszakítva ({exe}): a háttérfigyelő ki van kapcsolva"
                ));
            }
            if let Some(exe) = message
                .strip_prefix("launch aborted for ")
                .and_then(|value| value.strip_suffix(": another game session is already active"))
            {
                return Some(format!(
                    "Indítás megszakítva ({exe}): már fut egy másik játékmenet"
                ));
            }
            if let Some(exe) = message
                .strip_prefix("launch aborted for ")
                .and_then(|value| value.strip_suffix(": display switch failed"))
            {
                return Some(format!(
                    "Indítás megszakítva ({exe}): a kijelzőváltás nem sikerült"
                ));
            }
            if let Some(exe) = message
                .strip_prefix("cannot launch ")
                .and_then(|value| {
                    value.strip_suffix(": another game session or launch is already in progress")
                })
            {
                return Some(format!(
                    "A(z) {exe} nem indítható: már folyamatban van egy másik játékmenet vagy indítás"
                ));
            }
            if let Some(exe) = message
                .strip_prefix("pending rule for ")
                .and_then(|value| value.strip_suffix(" was disabled or removed"))
            {
                return Some(format!(
                    "A(z) {exe} függőben lévő szabálya le lett tiltva vagy el lett távolítva"
                ));
            }
            if let Some(err) = message
                .strip_prefix("ignored malformed config.json reload (")
                .and_then(|value| value.strip_suffix(')'))
            {
                return Some(format!(
                    "Hibás formátumú config.json újratöltés figyelmen kívül hagyva ({err})"
                ));
            }
            if let Some(pid) = message
                .strip_prefix("existing revert.json is owned by running process ")
                .and_then(|value| value.strip_suffix("; refusing to change the display layout"))
            {
                return Some(format!(
                    "A meglévő revert.json egy futó folyamathoz tartozik ({pid}); a kijelzőelrendezés módosítása megtagadva"
                ));
            }
            if let Some(pid) = message
                .strip_prefix("revert.json is owned by another running Sim Display process (pid ")
                .and_then(|value| value.strip_suffix(')'))
            {
                return Some(format!(
                    "A revert.json egy másik futó Sim Display folyamathoz tartozik (pid {pid})"
                ));
            }
            if let Some((label, program)) = message
                .strip_prefix("Running ")
                .and_then(|value| value.split_once(" hook: "))
            {
                return Some(format!("{label} parancs futtatása: {program}"));
            }
            if let Some(label) = message
                .strip_prefix("Skipped unsafe ")
                .and_then(|value| value.strip_suffix(" batch command or argument"))
            {
                return Some(format!(
                    "Nem biztonságos {label} batch parancs vagy argumentum kihagyva"
                ));
            }
            if let Some(label) = message
                .strip_prefix("Skipped unsafe ")
                .and_then(|value| value.strip_suffix(" hook command"))
            {
                return Some(format!("Nem biztonságos {label} parancs kihagyva"));
            }
            None
        })
        .or_else(|| {
            [
                ("detected ", "Észlelve: "),
                (
                    "could not read connected monitors: ",
                    "A csatlakoztatott kijelzők beolvasása nem sikerült: ",
                ),
                (
                    "monitor refresh failed: ",
                    "A kijelzők frissítése nem sikerült: ",
                ),
                ("capture failed: ", "A mentés nem sikerült: "),
                (
                    "triple failed: ",
                    "A háromkijelzős profil készítése nem sikerült: ",
                ),
                ("startup: ", "Indítás: "),
                (
                    "could not reduce idle working set: ",
                    "Az üresjárati memóriaterület csökkentése nem sikerült: ",
                ),
                ("save failed: ", "A mentés nem sikerült: "),
                (
                    "could not save watcher setting: ",
                    "A játékfigyelő beállításának mentése nem sikerült: ",
                ),
                (
                    "configuration load failed; defaults are in use: ",
                    "A konfiguráció betöltése nem sikerült; alapbeállítások használata: ",
                ),
                (
                    "could not remove recovery file: ",
                    "A helyreállítási fájl eltávolítása nem sikerült: ",
                ),
                ("restore failed: ", "A visszaállítás nem sikerült: "),
                (
                    "could not locate recovery file: ",
                    "A helyreállítási fájl helye nem található: ",
                ),
                (
                    "could not save current layout: ",
                    "A jelenlegi elrendezés mentése nem sikerült: ",
                ),
                (
                    "could not read current layout: ",
                    "A jelenlegi elrendezés beolvasása nem sikerült: ",
                ),
                (
                    "could not switch monitors off: ",
                    "A kijelzők kikapcsolása nem sikerült: ",
                ),
                ("applied '", "Alkalmazva: '"),
                ("applying '", "Alkalmazás: '"),
                ("apply failed: ", "Az alkalmazás nem sikerült: "),
                ("no profile '", "Nem található profil: '"),
                ("no rule for ", "Nincs szabály ehhez: "),
                (
                    "could not verify running games; keeping recovery layout: ",
                    "A futó játékok ellenőrzése nem sikerült; a helyreállítási elrendezés megőrzése: ",
                ),
                (
                    "could not confirm NVIDIA Surround is inactive; keeping recovery state: ",
                    "Nem sikerült megerősíteni az NVIDIA Surround kikapcsolását; a helyreállítási állapot megőrzése: ",
                ),
                (
                    "could not exit NVIDIA Surround; keeping recovery state: ",
                    "Nem sikerült kilépni az NVIDIA Surroundból; a helyreállítási állapot megőrzése: ",
                ),
                (
                    "re-applying layout after adapter restart failed: ",
                    "Az elrendezés újbóli alkalmazása a videokártya újraindítása után sikertelen: ",
                ),
                (
                    "could not restore NVIDIA Display/GPU scaling selection: ",
                    "Nem sikerült visszaállítani az NVIDIA kijelző/GPU méretezési beállítását: ",
                ),
                (
                    "could not check whether ",
                    "Nem sikerült ellenőrizni, hogy fut-e: ",
                ),
                ("launching ", "Indítás: "),
                ("started ", "Elindítva: "),
                ("launch failed: ", "Az indítás nem sikerült: "),
                ("failed: ", "Nem sikerült: "),
                ("could not find ", "Nem található: "),
                ("window rule failed: ", "Az ablakszabály nem sikerült: "),
                (
                    "window rule applied to ",
                    "Ablakszabály alkalmazva erre: ",
                ),
                (
                    "process list failed: ",
                    "A folyamatlista lekérése nem sikerült: ",
                ),
                (
                    "could not enumerate displays for fullscreen automation: ",
                    "A kijelzők felsorolása nem sikerült a teljes képernyős automatizáláshoz: ",
                ),
                (
                    "could not identify the game display: ",
                    "A játék kijelzője nem azonosítható: ",
                ),
                (
                    "NVIDIA Surround failed: ",
                    "Az NVIDIA Surround nem sikerült: ",
                ),
                (
                    "could not restore NVIDIA scaling mode: ",
                    "Nem sikerült visszaállítani az NVIDIA méretezési módot: ",
                ),
                (
                    "could not save confirmed profile: ",
                    "A megerősített profil mentése nem sikerült: ",
                ),
                (
                    "could not set HDR state: ",
                    "A HDR-állapot beállítása nem sikerült: ",
                ),
                (
                    "could not verify running games; keeping NVIDIA scaling recovery snapshot: ",
                    "A futó játékok ellenőrzése nem sikerült; az NVIDIA méretezési mentés megőrzése: ",
                ),
                (
                    "display adapter restart failed: ",
                    "A videokártya újraindítása nem sikerült: ",
                ),
                (
                    "scaling restore still failing after adapter restart: ",
                    "A méretezés visszaállítása a videokártya újraindítása után is sikertelen: ",
                ),
                (
                    "primary taskbar mismatch confirmed: ",
                    "Megerősített hibás fő tálca-elhelyezkedés: ",
                ),
            ]
            .iter()
            .find_map(|(prefix, translated)| {
                message
                    .strip_prefix(prefix)
                    .map(|suffix| format!("{translated}{suffix}"))
            })
        });
    match translated {
        Some(message) => Cow::Owned(format!("{timestamp}  {message}")),
        None => Cow::Borrowed(value),
    }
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
        assert_eq!(
            text(Language::Hungarian, "Resize window now"),
            "Ablak átméretezése most"
        );
        assert_eq!(text(Language::Hungarian, "Width"), "Szélesség");
        assert_ne!(
            text(
                Language::Hungarian,
                "The selected executable name is used to find the running game window."
            ),
            "The selected executable name is used to find the running game window."
        );
        assert_eq!(text(Language::Hungarian, "untranslated"), "untranslated");
        assert_eq!(status(Language::Hungarian, "idle"), "Készenlét");
        assert_eq!(
            status(Language::Hungarian, "game running: game.exe"),
            "Játék fut: game.exe"
        );
        assert_eq!(
            status(Language::Hungarian, "waiting for game.exe focus"),
            "Várakozás a fókuszra: game.exe"
        );
        assert_eq!(status(Language::English, "idle"), "idle");
    }

    #[test]
    fn common_activity_messages_are_localized_without_losing_timestamps() {
        assert_eq!(
            log_line(Language::Hungarian, "12:34:56  previous layout restored"),
            "12:34:56  Előző elrendezés visszaállítva"
        );
        assert_eq!(
            log_line(Language::Hungarian, "12:34:56  detected game.exe (pid 42)"),
            "12:34:56  Észlelve: game.exe (pid 42)"
        );
        assert_eq!(
            log_line(
                Language::Hungarian,
                "12:34:56  could not confirm NVIDIA Surround is inactive; keeping recovery state: timeout"
            ),
            "12:34:56  Nem sikerült megerősíteni az NVIDIA Surround kikapcsolását; a helyreállítási állapot megőrzése: timeout"
        );
        assert_eq!(
            log_line(
                Language::Hungarian,
                "12:34:56  iracing.exe lost focus - restoring layout"
            ),
            "12:34:56  iracing.exe elvesztette a fókuszt – elrendezés visszaállítása"
        );
        assert_eq!(
            log_line(
                Language::Hungarian,
                "12:34:56  engine crashed - restarting in 5s"
            ),
            "12:34:56  A motor összeomlott – újraindítás 5s múlva"
        );
        assert_eq!(
            log_line(Language::English, "12:34:56  previous layout restored"),
            "12:34:56  previous layout restored"
        );
    }
}
