# MEMORY.md — StreamCraft

Mémoire projet : décisions figées, contraintes, et pièges.  
**À lire avant toute décision d'archi.**  
**À mettre à jour** dès qu'une décision structurante est prise.

---

## État actuel

| Champ | Valeur |
|-------|--------|
| Phase roadmap | **R6 Craft app** (egui + craft-libs + MCP) — Tauri archivé |
| Code applicatif | Monorepo Rust ; GUI egui `apps/streamcraft` ; CLI/MCP Craft ; Tauri supprimé (dernier état : commit `e68165d`) ; Swift `archive/swift/` |
| Licence | **MIT** (`LICENSE`, 2026) |
| Bundle ID | `app.streamcraft.StreamCraft` |
| Nom produit desktop | **StreamCraft** (crates `streamcraft-*`) |
| Stack | Rust 2024 + **egui Craft GUI** (wry enfant) + CLI/MCP + Tokio + FFmpeg ; Tauri hors chemin produit |
| Tag legacy | `pre-rust` (Swift) ; Tauri era = `pre-craft` |

---

## Décisions

### D001 — Périmètre DRM (intention produit)
**Décision :** StreamCraft ne contourne aucun DRM et ne déchiffre pas de flux protégés. Pour la **release open source publique**, les flux chiffrés seront détectés et refusés avec un message utilisateur.  
**Date :** 2026-07-29  
**Source :** PRD §1, §3  
**Amendement :** voir D007 (report de la gate en version de test)

### D007 — Gate DRM reportée (version de test)
**Décision :** En version de test / MVP interne, on **n'implémente pas** la détection/refus DRM (`EXT-X-KEY`, `ContentProtection`, messaging UI). Objectif : simplicité de mise en œuvre sur flux clairs et fixtures. La gate complète est intégrée **en fin de parcours**, avant déploiement open source public (ROADMAP Phase 9).  
**Toujours interdit :** tout code de contournement ou de déchiffrement DRM.  
**Date :** 2026-07-29  
**Source :** décision produit (session échafaudage)

### D002 — Stack
**Décision (amendée D020) :** historique Swift 6 + SwiftUI + WKWebView + URLSession + SQLite + FFmpeg.  
**Courant :** Rust 2024 + Tauri 2 (wry WebView) + React/Vite + Tokio/reqwest/rusqlite + FFmpeg sidecar.  
**Date :** 2026-07-29 / amendé 2026-11-24  
**Source :** PRD §6 + migration cross-platform

### D003 — Pipeline unidirectionnel
**Décision :** Architecture en couches descendantes (voir `ARCHITECTURE.md`). Pas de dépendances remontantes.  
**Date :** 2026-07-29  
**Source :** PRD §4

### D004 — Plugins différés
**Décision :** Le Plugin Manager est prévu en V2. Le MVP expose déjà des `protocol` stables (Detector, Parser, Downloader) pour éviter un refactor massif.  
**Date :** 2026-07-29  
**Source :** ROADMAP + anticipation minimale

### D005 — FFmpeg via wrapper isolé
**Décision :** Tout accès FFmpeg passe par un module `FFmpegWrapper` unique. Aucun autre module ne lie directement les libs.  
**Date :** 2026-07-29

### D008 — Technique Network Observer (Phase 1)
**Décision :** observation hybride —
1. `WKNavigationDelegate` (`decidePolicyFor` action/response) pour navigations document / réponses média ;
2. Script JS injecté (`atDocumentStart`) : Resource Timing + hooks `fetch` / `XMLHttpRequest` / éléments `video|audio|source`, relayé via `WKScriptMessageHandler` (`streamcraftMedia`).
**Pourquoi :** WKWebView n’expose pas un proxy HTTP complet ; cette approche suffit pour détecter `.m3u8` / `.mp4` sur beaucoup de players web sans API privée.
**Limites :** workers isolés, MediaSource buffered opaque, et certains players obfuscated peuvent échapper — à réévaluer en Phase 2/5 si besoin.
**Date :** 2026-07-29

**Amendement Craft (egui+wry, 2026-11-25) :** wry `window.ipc` = top-frame only → insuffisant (Detected vide sur rizmov film→iframe). Port exact Tauri/Swift : `apps/streamcraft/src/browser/macos_media_hook.rs` enregistre `WKScriptMessageHandler` `streamcraftMedia` + `MEDIA_HOOKS_JS` `forMainFrameOnly: false` via `WebViewExtMacOS::manager()`, + poller 250 ms (parité `spawn_media_poller`) pour ne pas dépendre des frames egui. Smoke OK : vidzy embed master/`gk=` + rizmov `sharecloudy` → `dotrab` m3u8.

### D009 — Bundle ID & déploiement
**Décision :** `app.openstream.OpenStream`, macOS 14.0+, Swift 6, génération via XcodeGen.
**Date :** 2026-07-29

### D011 — Paramètres réseau
**Décision :** le navigateur WKWebView suit le VPN/proxy **système**. Un proxy HTTP/SOCKS5 optionnel s’applique uniquement aux `URLSession` de détection/téléchargement.  
**Date :** 2026-07-29

### D012 — Licence MIT
**Décision :** licence produit **MIT** (2026-10-17). FFmpeg reste un binaire externe (LGPL) invoqué par `Process` — pas de linking libav* ; la LGPL FFmpeg s’applique au binaire FFmpeg, pas au code StreamCraft.  
**Date :** 2026-07-29

**Décision (amendée D017) :** FFmpeg invoqué via `Process`, pas de liaison libav*. Binaire **embarqué** dans le bundle (`Helpers/`) en priorité ; Homebrew/PATH seulement si Helpers absents. Remux `-c copy` + playlist HLS locales.  
**Stockage :** segments temporaires dans `~/Downloads/StreamCraft/.parts/<jobId>/`, MP4 final dans `~/Downloads/StreamCraft/`, **segments supprimés après assemblage réussi**. Pas de dossier Exports séparé.  
**Pourquoi :** simplicité LGPL + isolation de l’environnement système.  
**Date :** 2026-07-29 / amendé 2026-10-17

### D013 — Alignement A/V au mux
**Décision (amendée 5×) :**
- **Tout HLS MPEG-TS** (muxé ou démuxé) : remux via `playlist.m3u8` locaux (EXTINF). **Jamais** `-f concat` sur les `.ts` — étire les PTS ~+1,5 % (S01E05) ou drop des frames (audio séparé).
- **HLS démuxé** : un `ffmpeg` sur vidéo+audio `playlist.m3u8` **avec `-copyts`** (sans `-start_at_zero`). Les renditions partagent souvent une timeline MPEG ; si l’audio démarre plus tard (GoT FR seg1 @ +1,85 s), remettre A et V à 0 indépendamment avance tout le son — sync OK dans le player HLS, cassé dans le MP4.
- **DASH fMP4** : concat binaire brut + mux `-copyts`/`-start_at_zero` ; post `itsscale`/`atempo` seulement si skew résiduel.
**Date :** 2026-09-30

### D014 — Bloqueur popups + pubs (navigateur)
**Décision :** mono-onglet durci via `PopupGuard` — `window.open` neutralisé (JS), `target=_blank` **toujours cancel** en navigation (pas de vol de vue), `createWebView` n’ouvre in-place que lien **utilisateur + même site** ; cross-site (pubs) ignoré. Redirections auto **cross-site** : **blocage silencieux** (bandeau compteur), **jamais** d’alerte modale (spam stream sites). Même site / chaîne HTTP user : autorisé. Alertes/confirm/prompt JS avalés si popups ON. `WKContentRuleList` (`adblock-rules.json` v2). Headless CLI : mêmes garde-fous. Réglages **Paramètres → Navigateur**, défaut ON.  
Agent Cursor : règle `.cursor/rules/browser-no-ad-tabs.mdc`.  

**Amendement (2026-10-17) :** plus d’alerte modale « Y aller / Rester ici » (spam). `blockAutomaticRedirects` = blocage **silencieux** cross-site + bandeau. Chaîne HTTP 30x d’un chargement utilisateur autorisée jusqu’à `didFinish`.  
**Date :** 2026-10-01 / amendé 2026-10-17

### D015 — Auto-retry réseau (comportement par défaut)
**Décision :** un échec 429/502/503/504 (ou « segments en échec » après retries) **ne marque plus le job en failed définitif** d’emblée.  
1. Retry segment avec backoff + `Retry-After`  
2. Si le batch échoue encore → job repasse en `queued` avec cooldown (15s…3 min), jusqu’à 12 reprises auto  
3. Au bootstrap, les jobs `failed` à message transient sont re-queueés  
La relance manuelle reste disponible ; elle ne doit plus être le chemin nominal.  
**Date :** 2026-10-01

### D016 — MP4 progressif = stream disque
**Décision :** le téléchargement d’unités (dont MP4 progressif) utilise `URLSession.download(for:)` (fichier temp), jamais `data(for:)` qui charge tout en RAM. La normalisation leurre PNG→TS ne s’applique qu’aux petits segments HLS/CDN (≤32 Mo, extensions segment/leurre).  
**Date :** 2026-10-05

### D017 — FFmpeg embarqué (plus de dépendance Homebrew)
**Décision :** StreamCraft shippe ses propres `ffmpeg` / `ffprobe` **statiques** (universal arm64+x86_64) dans `Contents/Resources/Helpers/`.  
- Fetch : `scripts/fetch-bundled-ffmpeg.sh` (source https://ffmpeg.martin-riedl.de/ release)  
- Résolution : **bundle d’abord**, puis `STREAMCRAFT_FFMPEG`, puis Homebrew/PATH en secours uniquement  
- Les binaires ne sont pas dans git (poids) ; le script + `Vendor/ffmpeg/README.md` documentent la procédure  
- Toujours invoqué via `Process` (pas de linking libav*) — compatible D005 / licence app encore ouverte  
**Pourquoi :** un `brew upgrade` (ex. x265 soname) cassait tous les assemblages ; inacceptable.  
**Date :** 2026-10-17  
**Amende :** D010 / case « Distribution FFmpeg : Homebrew only » — Homebrew n’est plus le chemin nominal.

### D018 — CLI headless / agent
**Décision :** `streamcraft-cli` exécute download/assemble **sans** l’app GUI.  
- Sources pipeline partagées compilées dans le target CLI + façade `OpenStreamCore/` (`HeadlessDownloadService`, `HeadlessBrowserSession`, JSON agent)  
- Prefs runtime : `SettingsCore.swift` (`AppPreferences` snapshot) ; UI AppKit reste dans `AppSettings`  
- DB dédiée `Application Support/StreamCraft/cli-store/` (flag `--shared-db` pour partager l’app)  
- Contrat agent : JSON Lines stdout + exit codes documentés dans `docs/cli.md` (playbook agent)  
- Phase B : `fetch` via WKWebView offscreen (`NSApplication` accessory) ; titres via `PageTitleResolver` (`--title` prioritaire)  
- `season` : résolution page via favoris (`SeasonResolver` : bookmark titre → sinon search sites favoris) puis énumération (1) catalogue `/data/eps_{id}.txt`, (2) pattern `/tv/{id}/s/{S}/e/{E}`, (3) DOM ; défaut list-only ; `--auto-download` séquentiel + export Jellyfin série ; pick HLS vidéo vs `index-a1`  
- `flix` : digest nouveautés hubs favoris via RSS (`FlixService` / `flix_seen.json`) — propose, n’auto-télécharge pas ; `pick --enqueue` → `season`/`fetch`

- Install agent type : `~/.local/opt/streamcraft/` + symlink `~/.local/bin/streamcraft` ; exports défaut `~/Downloads/StreamCraft`  

- Inbox `--via-app` conservée comme pont optionnel vers la GUI  
**Date :** 2026-10-17

### D019 — Flix (digest CLI)
**Décision :** sous-commande `flix` native (scan/digest/bootstrap/seen/pick). Source V1 = RSS hub (`{origin}/engine/rss.php` si dispo) ; normalisation host → favori ; hubs sans RSS = skip. Seen à la proposition (`--mark-seen`), pas au download. Doc publique : placeholders uniquement (pas de noms de sites).  
**Date :** 2026-10-17


### D020 — Rewrite Rust + Tauri (cross-platform)
**Décision :** rewrite complète (choix 1B) — Swift gelé sous `archive/swift/` ; stack cible Rust + Tauri 2 + frontend web (choix 2A).  
**CLI headless :** scrape reqwest + heuristiques + `--cookies` ; pages JS via `--via-app` / socket GUI local (`127.0.0.1:8787`, pas de CEF).  
**FFmpeg :** sidecars multi-OS dans `resources/ffmpeg/{os-arch}/` (esprit D017).  
**DRM :** gate réintégrée (`drm_gate` prefs ; refus `#EXT-X-KEY` / ContentProtection).  
**Date :** 2026-11-24  
**Source :** plan migration Rust Tauri  
**Amendement :** remplacé par D021 pour la release Craft ; Tauri n’est plus le shell desktop nominal.

### D021 — Craft app (egui + craft-libs + MCP)
**Décision :** StreamCraft devient une **Craft app** pour la prochaine release (v0.3).
- **UI :** egui / eframe (`apps/streamcraft`, binaire `streamcraft-app`) — **pas** de Tauri / React / TS handwritten. Tauri supprimé (dernier état : commit `e68165d`).
- **craft-libs :** pin git unique (`CRAFT_LIBS_REV` dans le `Cargo.toml` workspace) ; deps : `craft-ai-core`, `craft-jsonrpc` (+ craft-ui/window au besoin). Pas de dépendance app→app.
- **Agents :** `streamcraft mcp` (stdio) **refuse** de démarrer sans `--automation-read-root` et `--automation-write-root` ; I/O fichiers hors racines = erreur. Toute feature GUI a un chemin headless CLI/MCP (D018 conservé).
- **Nommage binaires (départ Craft SHOULD) :** CLI reste **`streamcraft`** (contrat agent D018 / docs) ; GUI = **`streamcraft-app`**. Les apps Craft siblings utilisent souvent `<app>` GUI + `<app>-cli` ; on inverse volontairement pour ne pas casser les agents existants.
- **Webview (départ Craft SHOULD #11) :** le produit **exige** un navigateur pour la détection média (D008). Shell = **wry** enfant natif (pas Electron/Tauri, pas d’UI JS). Script d’observation réseau = exception produit documentée ; pas de frontend web app.
- **FFmpeg :** toujours sidecar process (D005/D017) ; **obligatoire dans les artefacts release** (`resources/ffmpeg/{os-arch}/` + copie `Helpers/` à côté des binaires). `doctor` expose `source` ; packaging échoue si non-bundled.
- **Version :** workspace → **0.3.0**.
**Amendement (2026-11-25, alignement Craft siblings) :**
- Pin craft-libs → **`a4db799…`** (FilmCraft) — `05b99ee` n’a pas `craft-host` / umbrella `craft`.
- MCP = **`rmcp` 3.5+** + `craft-jsonrpc` async_lines (plus de JSON-RPC hand-rolled).
- Racines = **`cap-std`** fail-closed à l’ouverture (`AutomationRoots::open`).
**Amendement (2026-11-25, reprise produit) :**
- Le premier shell egui était un squelette ; **GUI produit reste egui** (`streamcraft-app`) — design ink-studio violet (`theme.rs`).
- Parité P0 portée depuis la logique Tauri (`apps/desktop/src-tauri`) vers egui+wry : détection HLS/DASH, cookies, feuille download, queue, settings, mux via core.
- Tauri (`apps/desktop`) supprimé (dernier état : commit `e68165d`), le 2026-11-27 ; pas de GUI produit.
- Craft agent surface : `streamcraft` CLI + `streamcraft mcp` (rmcp / cap-std).

**Date :** 2026-11-25  
**Source :** décision produit (session Craft)

### D022 — Fiabilité du pipeline de téléchargement (audit Rust)
**Décision :**
- Segments écrits en `<nom>.part` puis renommés : seul un fichier complet porte le nom final. Timeout réseau = inactivité (`read_timeout` 60 s), jamais total.
- `run_job` laisse toujours un job en erreur à `Failed` ; `Cancelled` est collant (seuls `resume`/`request_assemble` en sortent) et interrompt le téléchargement en cours.
- GUI : un seul ordonnanceur (`StreamCraftApp::pump`), borné par `max_concurrent_jobs`, jobs pris via `DownloadQueue::claim_next` (atomique). Cookies/referer passés à `enqueue_media` (`JobCredentials`), plus de `set_job_credentials`.
- Cookie de session envoyé seulement au même hôte ou aux hôtes partageant les deux derniers labels (`planner::cookie_allowed`) ; proxy invalide = téléchargement refusé, jamais de sortie directe silencieuse.
- DASH : MPD `dynamic` refusé ; MPD avec `ContentProtection` refusé (aucun déchiffrement, cohérent D001).
- Linux : X11 forcé via `NativeOptions::event_loop_builder` + `with_x11()` (winit ≥ 0.29 ignore `WINIT_UNIX_BACKEND`). GTK doit suivre : `gdk::set_allowed_backends("x11")` avant `gtk::init`, sinon wry (`downcast_ref::<X11Display>().unwrap()`) panique au lancement sous Wayland (0.4.0, CachyOS). Les tests Docker sans Wayland ne le voient pas : tester sous `weston --backend=headless --xwayland`.
- Linux : le gestionnaire d'erreurs Xlib de winit est global au processus ; une erreur X de GTK/WebKit (ex. `GLXBadWindow` quand le rendu DMA-BUF de WebKit échoue, GPU NVIDIA) finit dans `latest_error` et winit panique au focus suivant (0.4.1). Parades : `register_xlib_error_hook` qui ignore les erreurs d'un autre `Display` que celui de winit (`linux_webview::isolate_x_errors`) + `WEBKIT_DISABLE_DMABUF_RENDERER=1` par défaut.
- WebView wry : bornes passées en **pixels physiques** (points egui × `pixels_per_point`). En enfant X11, wry applique une taille logique comme des pixels (il ne divise que par l'échelle GTK entière) : à 1,33 la WebView était à 75 % et décalée (0.4.2). Banc visuel : Xvfb + `WINIT_X11_SCALE_FACTOR=1.333` + `import -window root`.
- Linux : WebKitGTK n'avance que dans `pump_gtk`, appelé une fois par frame egui. Au rythme idle (200 ms) l'affichage et les entrées de la page tombaient à 5 Hz (« navigation lente », 0.4.3) → repaint 16 ms tant que Browse + navigateur sont actifs. Mesure : captures `xwd` rafale d'un compteur rAF (le fps rAF seul ne le montre pas, il tourne dans le process web).
- Polices egui embarquées : pas de ★ ☆ ← → (rendus ▯). Icônes de la barre Browse dessinées au `Painter` (`paint_star`, chevrons).
- CLI `fetch` : suit les iframes de lecteur (1 niveau, 4 max) ; le flux trouvé prend l'iframe comme Referer. `download` refuse les pages et renvoie vers `fetch`.
- `same_stream_family` : même fichier, ou même dossier **seulement** pour un CDN gated par vidéo (vidzy `urlset`). Le dossier seul fusionnait deux films d'un dossier plat (`sharecloudy …/files/aa/<id>.m3u8`) : le 2e film n'apparaissait plus dans Detected (0.4.4).
- `cli_jobs.json` : écriture atomique + `CliJobStore::update` sous verrou fichier.
- Parité mux Swift : sous-titres HLS (playlist WebVTT) joints en un `.vtt` ; timeline vidéo étirée compactée (`-itsscale` + `atempo`) avant tout recalage ; fenêtre « Ajuster sync » (Queue → Sync…). Le ratio de skew arrondit le fps mesuré au débit standard (24/25/29,97…) : sans ça, ffmpeg annonce ~25,4 fps après compaction et la correction se réappliquait à chaque passage (défaut hérité du Swift).
- FFmpeg sans action utilisateur : embarqué dans chaque release (`.app` → `Contents/Helpers`, Linux/Windows → `Helpers/` à côté des binaires, `FFMPEG-NOTICE.txt` joint) ; les scripts de packaging échouent si le binaire packagé ne résout pas son ffmpeg seul (bug corrigé : le résolveur ignorait `Contents/Helpers`, l'app publiée dépendait de Homebrew). Filet : installation à la demande (bouton GUI, `streamcraft doctor --install-ffmpeg`, `install.sh`) dans `<data dir>/StreamCraft/ffmpeg/<os-arch>/`, archive vérifiée SHA-256 contre la somme publiée. Sources : Martin Riedl (macOS, GPL probable) ; BtbN **LGPL** (Linux/Windows).
- Segments HLS renommés en extension média (`.ts`/`.m4s`) : ffmpeg ≥ 7 refuse `.jpg`/`.js`… (`extension_picky`).
**Date :** 2026-11-27  
**Source :** audit de code (session Claude Code)

---

### D023 — Gate DRM + plugins déclaratifs (Phase 9 / Phase 7 Rust)

- Gate DRM **toujours active**, non désactivable (`prefs.drm_gate` conservé pour compat JSON, ignoré). Détection unique : `media/protection.rs` (HLS `EXT-X-KEY`/`SESSION-KEY` METHOD≠NONE sur master + media playlist, DASH `ContentProtection`/cenc/mp4protection). GUI : carte Detected sans bouton Download ; CLI : exit 7 (`drm`). Aucun code de déchiffrement.
- Plugins = fichiers TOML/JSON déclaratifs dans `<data_dir>/StreamCraft/plugins/` (règles pattern → hls/dash/progressive/ignore), **aucun code tiers exécuté**. `media/plugins.rs`, manager global chargé une fois (exception singleton, hook dans `MediaDetector::classify` / `MediaURLHeuristics::looks_like_media`). Doc : `docs/plugins.md`.

### D024 — File persistante, via-app GUI, update check

- File GUI persistée dans `jobs.sqlite` (blob JSON du job, **cookie_header inclus** pour pouvoir reprendre un flux authentifié). Au redémarrage, les jobs non terminés reviennent en `Paused` (pas de réseau sans clic). Completed/Cancelled retirés du store.
- La GUI écoute `--via-app` sur 127.0.0.1 uniquement (port occupé = log, pas d'erreur). `Fetch` d'une URL média = mise en file, pas de HTML (timeout côté CLI).
- Check de version : GET GitHub releases/latest une fois par lancement, User-Agent `StreamCraft/<version>`, bannière dismissible ; notifications via `notify-rust`.

## Ouvert / à trancher

- [x] Licence → **MIT** (2026-10-17)
- [x] Distribution FFmpeg : **embarqué** (`Helpers/`, fetch script) — Homebrew secours seulement (D017)
- [ ] Bundle identifier — **tranché :** `app.openstream.OpenStream` (D009)
- [ ] Stratégie App Sandbox + entitlements réseau / downloads folder — **sandbox ON** (network client + downloads + user-selected R/W) ; à valider en usage réel
- [ ] Format d'export MVP : MP4 uniquement, ou MKV aussi
- [ ] Qualité HLS par défaut : meilleure disponible vs choix utilisateur dès le MVP

---

## Pièges connus

### WebKit / réseau
- `WKWebView` ne expose pas nativement tout le trafic HTTP comme un proxy. Il faudra probablement combiner `WKURLSchemeHandler` (limité), observation via `WKScriptMessageHandler` + hooks JS, et/ou `URLProtocol` / instrumentation côté session custom. **À prototyper tôt (Phase 1).**
- Les cookies de `WKHTTPCookieStore` doivent être synchronisés vers `URLSession` pour que les téléchargements authentifiés fonctionnent.

### HLS
- Playlists master vs media : toujours résoudre la variante choisie avant de télécharger les segments.
- Live vs VOD : le MVP cible **VOD / playlists finies** (`#EXT-X-ENDLIST`). Live en continu est hors MVP.
- `EXT-X-MAP` (init segment fMP4) : à gérer dès le support fMP4 HLS, sinon fichiers incomplets.
- `#EXT-X-KEY` / DRM : **ignoré en version test** (D007) ; **refus obligatoire** avant release publique (D001, Phase 9). Ne pas construire de déchiffrement « en attendant ».
- **Vidzy / urlset `gk=` (2026-11-25) :** le master froid n’a pas `gk`. Seg 1–9 → 200 ; dès ~seg 10 → **403**. Le player ajoute `gk=` sur les media playlists (`index-v*`). Ce n’est **pas** Tauri vs Craft : même `DownloadService`. Tauri marchait parce que PopupGuard capturait l’URL déjà unlockée. Fix : préférer / propager `gk` (`media/cdn_gate.rs`) ; ne pas auto-enqueue un master verrouillé.

### DASH
- Phase 6 : `DASHParser` (SegmentList / SegmentTemplate / BaseURL). Audio DASH auto-inclus si une seule piste ; sinon sheet. Subs en sidecar `.vtt`. Pas de gate DRM (Phase 9).

### FFmpeg
- Remux (copy) vs re-encode : préférer remux (`-c copy`) quand les codecs sont compatibles conteneur.
- Chemins avec espaces / Unicode : toujours passer des URL file ou arguments correctement quotés via Process API typé, pas de shell string.
- **Sync A/V (DASH / pistes séparées)** : préserver la timeline Period (`-copyts` à l’assemblage + mux, `-start_at_zero` une fois). Ne pas appliquer `make_zero`/`genpts`/`itsoffset`/`atempo` séparément sur A et V. Fichiers déjà exportés avec dérive non linéaire : re-télécharger.

### Concurrency
- La download queue et le network observer sont des candidats naturels à `actor`.
- Ne pas bloquer le MainActor avec du parsing ou de l'I/O FFmpeg.

---

## Journal (court)

| Date | Note |
|------|------|
| 2026-07-29 | Création CLAUDE.md, MEMORY.md, ARCHITECTURE.md, ROADMAP.md à partir du PRD draft |
| 2026-07-29 | D007 : gate DRM reportée à la Phase 9 (release publique) ; version test sans détection/refus |
| 2026-07-29 | Phase 0+1 : XcodeGen app, browser, CookieBridge, NetworkObserver (D008), tests heuristics |
| 2026-07-29 | Phase 2 : MediaDetector, HLSParser (master/media/fMP4), MediaCatalog, UI médias classifiés, 11 tests |
| 2026-07-29 | Fix : MediaCatalog branché sur tous les candidats (xhr/fetch), pas seulement navigation |
| 2026-07-29 | Phase 3 : DownloadQueue, SQLite jobs, HLS/progressive download, UI progress/cancel/resume |
| 2026-07-29 | Phase 5 + Settings : dossier, proxy/VPN, retries, choix qualité HLS, cleanup .parts |
| 2026-07-29 | Indicateur VPN système (utun/ipsec/ppp) dans toolbar + réglages |
| 2026-07-29 | Phase 6 : DASHParser, download/assemble DASH, audio/subs optionnels, sheet options, fixtures |
| 2026-07-29 | Favoris sites (BookmarkStore JSON) + Phase 7 PluginManager / ExampleMediaHintPlugin / PLUGIN_AUTHOR.md |
| 2026-07-29 | Phase 8 : historique, batch URLs, auto-enqueue, streamcraft-cli (inbox locale) |
| 2026-07-29 | Nomenclature export configurable (Jellyfin film/série + custom) + titre/année au download |
| 2026-07-29 | Download : fenêtre glissante segments + réglage concurrence (défaut 8, max 16) |
| 2026-08-17 | Dépôt public + release v0.1.0 ; install.sh + setup FFmpeg in-app via Homebrew |
| 2026-09-08 | Fix sync A/V au mux (genpts / avoid_negative_ts + fallback aresample) — cas Lanterns |
| 2026-09-08 | UI « Réparer sync » (téléchargements + historique) pour MP4 déjà exportés |
| 2026-09-08 | Feuille « Ajuster sync » : décalage audio manuel ±2 s (cas ~1 s restant) |
| 2026-09-08 | Sync dérive : étirement audio (atempo) pour coller à la durée vidéo |
| 2026-09-08 | Garde-fou : refus export si |durée A−V| > 1 s (segments incomplets) ; Sync UI avertit |
| 2026-09-08 | Mux type lecteur : align PTS + `-t min(A,V)` ; bouton « Recaler comme le lecteur » |
| 2026-09-08 | D013 amendé : `-copyts` / timeline Period ; atempo post-hoc insuffisant si dérive non linéaire |
| 2026-09-08 | D013 v3 : concat fMP4 brut (pas de remux intermédiaire) + itsscale/atempo si skew ; fix r=-1 |
| 2026-09-08 | D013 v4 : Lanterns = HLS TS démuxé ; mux via playlist.m3u8 locaux (concat TS cassait le sync) |
| 2026-09-08 | Validé utilisateur : S01E04-10.mp4 sync A/V parfait (mux m3u8 locaux) |
| 2026-10-01 | D014 : bloqueur popups (WKUIDelegate) + adblock (WKContentRuleList) ; toggles Paramètres |
| 2026-10-17 | D014+ : `PopupGuard` — blank cross-site bloqué ; `window.open` null ; headless + règle Cursor |
| 2026-10-17 | D014++ : redirects cross-site = silence (bandeau) ; plus de modal spam ; JS alert/prompt avalés |
| 2026-10-17 | D019 : `flix` digest RSS hubs favoris (scan/digest/pick) |
| 2026-10-01 | D015 : auto-retry job 429/503 (cooldown + bootstrap) — relance manuelle plus le chemin nominal |
| 2026-10-05 | D016 : MP4 progressif via URLSession.download (plus de data(for:) en RAM) |
| 2026-10-17 | D017 : FFmpeg statique embarqué (Helpers) — plus de casse via brew/x265 |
| 2026-10-17 | D018 : streamcraft-cli headless (download/fetch/JSON agent) |
| 2026-10-17 | D018+ : `season` (eps_*.txt / watch-path / DOM) ; pick HLS vidéo ; doc agent |
| 2026-10-17 | Doc publique : placeholders (pas de noms/hôtes de sites stream) |
| 2026-10-17 | Licence produit → MIT (`LICENSE`) |
| 2026-10-17 | `SeasonResolver` : `season '<show>'` via favoris/search sites — plus besoin d’URL page |
| 2026-10-01 | Segments HLS « .image » : faux en-tête PNG devant MPEG-TS (TikTok CDN) — strip + rename .ts avant FFmpeg |
| 2026-10-01 | Bug suite : download renommait en `.ts` mais playlist gardait `.image` — reconcile URIs avant mux |
| 2026-10-01 | Fix assemble .image : planifier déjà en `.ts`, réécrire playlist depuis fichiers réels, re-DL si segments manquants |
| 2026-11-24 | D020 : rewrite Rust + Tauri 2 ; Swift → `archive/swift/` ; workspace Cargo + CLI + desktop |

| 2026-11-24 | Parité Swift→Tauri : inventaire 48 features (PARITY_SWIFT agent store) ; P0 = MediaDownloadSheet + VPN scutil + Settings dossiers/VPN/proxy/naming |

| 2026-11-24 | **Renommage produit desktop Rust → StreamCraft** : `productName` / titre fenêtre / brand UI / bundle `app.streamcraft.StreamCraft` ; icône hibou+clap (stipple violet) via `tauri icon`. Crates renommés `streamcraft-*`. Dossiers data/exports → `StreamCraft`. |

| 2026-11-24 | CLI binary renamed **`streamcraft`** (crate package remains `streamcraft-cli`). |

| 2026-11-25 | D021 : Craft app egui + craft-libs + MCP ; Tauri → archive/tauri-desktop ; v0.3.0 ; FFmpeg bundle release |
| 2026-11-25 | Release **v0.3.0** : artefacts Craft (`StreamCraft.app` zip, CLI macOS/Linux aarch64, `streamcraft-app` Linux). Linux bins rebuilt on Debian bookworm (glibc ≤ 2.34). Icon Dock : AppIcon.icns squircle ; Assets.car Tahoe Liquid Glass reporté. |
| 2026-11-25 | **Repos séparés :** `ROSITO/StreamCraft` = stack Rust/Craft ; `ROSITO/OpenStream` = Swift only (ne pas pousser le Rust sur OpenStream). |
| 2026-11-25 | Craft Favorites UI (★ + Annuaire / sidebar) sur `BookmarkStore` ; release **v0.3.1**. |
| 2026-11-26 | Linux GUI Wayland (CachyOS) : wry child = X11 only → `WINIT_UNIX_BACKEND=x11` + gtk pump (`linux_webview.rs`). Supersedes bare `build_as_child` on Wayland. User: "window handle kind is not supported". |
