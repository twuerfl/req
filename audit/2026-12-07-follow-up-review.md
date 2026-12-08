# Follow-up-Review `req` — 2026-12-07

| | |
|---|---|
| Stand | `main` @ `b9fecb1` (nach den Korrekturen #28, #29, #30) |
| Bezug | `audit/2026-12-07-code-review.md` (22 Befunde) |
| Methode | Rein lesender Review durch einen KI-Agenten. Er hat jedes ursprüngliche Szenario mit dem neuen Binary nachgestellt und gezielt Umgehungen gesucht, den neuen Code geprüft sowie ReqIF-Adapter und Audit-Module erstmals gelesen. Die Hauptsitzung hat #7 (ohne Symlink: `.git/config` wird über MCP `req_publish` überschrieben) und B3 (`llr-0001` neben `LLR-0001`) unabhängig bestätigt. |

## A — Nachprüfung der 22 Befunde

| # | Befund (kurz) | Ergebnis | Rest / Umgehung |
|---|---|---|---|
| 1 | Ancestor-IDs im Upstream-Lock | behoben | — |
| 2 | Import-ID → Pfad | teilweise | IDs, die sich nur in Groß-/Kleinschreibung unterscheiden, gelten als verschieden (siehe B3). |
| 3 | Frontmatter-Injection | behoben | Typverlust bei Plain-Tokens siehe B10. |
| 4 | `check` nur aus Cache | behoben | — |
| 5 | Veraltete/duplizierte Refs | behoben | — |
| 6 | Bundle-Namespace | behoben | — |
| 7 | `publish`-Ziel beliebig | teilweise | MCP `req_publish` mit `output: ".git/config"` (bestätigt), `.mcp.json` oder einem Pfad über einen Symlink im Projekt überschreibt beliebige Dateien. |
| 8 | `migrate` verliert Daten | teilweise | `tool_version` wird weiter gestempelt (Provenienz-Wäsche); rc=0 trotz Fehler; verschachtelte Felder werden zu Text; `check-provenance` übergeht unlesbare Dateien. |
| 9 | MCP-Re-Import bestätigt Links | teilweise | MCP `req_remove` (Draft) und danach `req_import` stempelt die Hashes neu. |
| 10 | Byte-Slicing | behoben | — |
| 11 | Symlinks in `external/` | behoben | — |
| 12 | Scan ohne Transaktion | behoben | Neuer Fehler im Commit-Pfad siehe B1. |
| 13 | Nicht-UTF-8 bricht Scan ab | behoben | Folgefehler im Audit siehe B8. |
| 14 | Unbekannte Tags unsichtbar | behoben | Regression siehe B4; Datei/Zeile fehlen (B11). |
| 15 | Doppelte IDs | behoben | Groß-/Kleinschreibung nicht erkannt (B3). |
| 16 | JSON ohne Status = approved | behoben | — |
| 17 | Attributreihenfolge | behoben | — |
| 18 | Ignorierte Upstream-Dateien | teilweise | Ein ignoriertes Verzeichnis meldet Git nur als Verzeichnis → gilt als clean. |
| 19 | schema_version-Zeilen | behoben | — |
| 20 | Host-Fallback/Pagination | behoben | Hinweis siehe B15. |
| 21 | Pull nicht atomar | behoben | Die Tauschphase selbst ist nicht atomar (geringes Risiko). |
| 22 | MCP-Pfade | teilweise | Die Prüfung ist rein lexikalisch: Ein Symlink im Projekt, der nach außen zeigt, öffnet fremde Dateien. |

## B — Neue Befunde

| # | Schwere | Ort | Befund | Szenario | Status |
|---|---|---|---|---|---|
| B1 | hoch | `engine.rs` (scan), `cache.rs` (commit) | Ein fehlgeschlagenes `COMMIT` lässt die Transaktion offen, ohne Rollback. | Der MCP-Server scannt, während ein Leser einen Lock hält → „database is locked“; danach „cannot start a transaction within a transaction“ bis zum Neustart des Servers, folgende Schreibvorgänge gehen verloren. | reproduziert |
| B2 | hoch | `audit/coverage_map.rs` | Der Symbol-Fallback überschreibt Zeilendaten und gleicht per Teilstring ab. | Nie ausgeführtes `fn load` neben ausgeführtem `fn load_all` → „100 % hit“. | reproduziert |
| B3 | hoch | `namespace.rs`, `engine.rs` (import) | IDs, die sich nur in Groß-/Kleinschreibung unterscheiden, gelten als verschieden; der Dateipfad entsteht aus der ID. | MCP `req_import` `id:"llr-0001"` → neue Datei neben `LLR-0001.md` (bestätigt); unter Windows/macOS dieselbe Datei → approved Anforderung überschrieben. | Logik reproduziert |
| B4 | mittel | `engine.rs` (scan) | Ein `REQ:`-Tag auf eine gepullte Upstream-ID wird als „undefined requirement“ gemeldet. | Nach `req pull`: `// REQ: TOP:HLR-0001` → Fehler mit irreführendem Text. | reproduziert |
| B5 | mittel | `upstream.rs` (`select_files` vs. Lock-Prüfung) | `select_files` übernimmt versteckte Verzeichnisse, die die Lock-Prüfung danach ablehnt. | Upstream mit `requirements/.archive/HLR-0002.md` → nach dem Pull scheitern `check` und `pull`. | reproduziert |
| B6 | niedrig | `engine.rs` (scan), `cli.rs` | `scan --source <dir>` löscht alle übrigen Refs; die Hilfe zu `--clear` ist irreführend. | `req scan --source other` → `llr_implemented` fällt auf 0. | reproduziert |
| B7 | niedrig | `cli.rs` (check) | `check` braucht jetzt einen Schreib-Lock; parallele Aufrufe scheitern sofort. | 6 parallele `req check` → 5× „locked“. | reproduziert |
| B8 | niedrig | `audit/triviality.rs` | `read_to_string` ohne Dateinamen, scheitert an Nicht-UTF-8. | `audit triviality` → „stream did not contain valid UTF-8“. | reproduziert |
| B9 | niedrig | `audit/coverage_map.rs` | Unbegrenzte Zeilenregion aus dem Report. | Region bis `u64::MAX` → Speicher und Laufzeit ohne Grenze. | reproduziert |
| B10 | niedrig | `markdown.rs` (`yaml_token`) | YAML-Sonderwerte bleiben ungequotet; DEL macht die Datei unlesbar. | `parent:"null"` → Parent verschwindet; `\u007f` im Titel → Datei nicht mehr lesbar. | reproduziert |
| B11 | niedrig | `trace.rs`, `cli.rs` | LLR-0050 verlangt Datei und Zeile bei unbekannten Tags; ausgegeben wird nur die ID. | — | reproduziert |
| B12 | niedrig | `scanner.rs`, `cache.rs`, Tests | LLR-0033 (inkrementeller Scan) ist nicht umgesetzt, aber getaggt; 6 Tests tragen `VERIFIES` → falscher Trace-Nachweis; widerspricht LLR-0050. | — | am Code bestätigt |
| B13 | niedrig | `audit/independence.rs` | Ohne Feature `git` wird die Prüfung übersprungen; rc=0 auch mit `--strict`. | — | reproduziert |
| B14 | niedrig | `engine.rs` (import), ReqIF | Doppelte IDs in einem Import: die letzte gewinnt still. | JSON mit zweimal `LLR-0005` → „Imported 2“, eine Datei. | reproduziert |
| B15 | niedrig | `req_host/lib.rs` | Bei Rebase-Merges mit mehreren Commits sind die SHAs auf `main` nicht in `pulls/{n}/commits` → Fehlalarm „unreviewed“ (sichere Richtung); der Kommentar ist falsch. | — | plausibel |
| B16 | niedrig | `namespace.rs`, `upstream.rs` | Windows-Gerätenamen (`CON`, `NUL`, `COM1`) gelten als sichere ID bzw. sicherer Lock-Key. | — | plausibel |

## Geprüft und unauffällig

ID- und Namespace-Prüfung, Lock-Prüfung gegen `..`, `.`, `\`, `:` und absolute Keys; `load_external` mit Symlink- und Namespace-Prüfung; Frontmatter-Quoting gegen `&`, `*`, `!`, `~`; Scan-Transaktion bei konkurrierenden Lesern; keine quadratische Laufzeit in `check` (0,13 s im Testprojekt); `all_pages` mit Abbruchgrenze; ReqIF-Adapter ohne Panics; `mutation.rs` ohne Befund.

## Entscheidungen

- LLR-0033 wird auf `deprecated` gesetzt und die falschen Tags werden entfernt, statt das Überspringen umzusetzen.
- TST-0040 (Tests zu LLR-0033) wird ebenfalls auf `deprecated` gesetzt; die Tests bleiben ohne Tags als Regressionstests.
- Befund #8, Teil `tool_version`: `migrate` stempelt weiter, wie es das freigegebene LLR-0013 verlangt (Entscheidung vom 2026-12-08).
- `req_remove` bleibt über MCP für Entwürfe erhalten. Löschen und neu Importieren innerhalb eines Pull Requests erscheint im Entscheidungsbericht als `confirmed` (der Bericht vergleicht mit dem Ziel-Branch); damit ist die Hintertür aus #9 sichtbar und wird beim Merge entschieden. Dafür gibt es einen eigenen Test (TC-0051-09).

## Behebung

| PR | Befunde |
|---|---|
| [#31](https://github.com/twuerfl/req/pull/31) | 7, 22, 2/B3, 9, B1, B16 |
| [#32](https://github.com/twuerfl/req/pull/32) | 8, 18, B2, B4–B15; außerdem zählen `deprecated`/`rejected` Requirements nicht mehr als Lücke |
| C | Zweiter Follow-up (2026-12-08): R1 `scan --source` mit relativem `--base` verdoppelte Refs; R2 (Rest von #7) MCP `req_publish` über einen Symlink `.req/bundle` nach außen; `-f json` wurde von vielen Befehlen ignoriert (jetzt JSON oder Fehlermeldung) |
