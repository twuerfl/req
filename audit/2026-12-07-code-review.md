# Code-Review `req` — 2026-12-07

| | |
|---|---|
| Stand | `main` @ `1c3bbff` |
| Umfang | `req_lib`, `req_engine`, `req_cli`, `req_mcp`, `req_host` (~14 000 Zeilen Produktivcode) |
| Methode | Rein lesender Review durch einen KI-Agenten. Er hat jeden Befund in Wegwerf-Projekten mit `target/debug/req` bzw. `req-mcp-server` (stdio-JSON-RPC) nachgestellt. Die Befunde #2, #3, #4, #5 und #8 hat die Hauptsitzung zusätzlich unabhängig bestätigt. |
| Nicht tief geprüft | ReqIF-Adapter (Feature `reqif`), Audit-Module (triviality, mutation, coverage_map) |

Status: **reproduziert** = mit einem Experiment nachgestellt; **plausibel** = am Code belegt, aber nicht nachgestellt.

## Befunde

| # | Schwere | Datei:Zeile | Befund | Szenario | Status |
|---|---|---|---|---|---|
| 1 | kritisch | `req_engine/src/upstream.rs:342-397` | Ancestor-IDs aus dem `upstream.lock` des Upstreams werden nicht validiert; `ext_root.join(id)` geht an `remove_dir_all`/`rename`. | Upstream-Lock enthält `id="../llr"`, `via="TOP"` → `req pull` löscht das lokale `requirements/llr/` (auch approved) und ersetzt es; `req check` meldet danach 0 Fehler. Mit `../../..` würde das Projekt samt `.git` gelöscht. Per MCP `req_pull` auslösbar. | reproduziert |
| 2 | kritisch | `req_engine/src/adapter/markdown.rs:443` (`path_in_requirements_dir`), `engine.rs:1663` | Importierte IDs werden nicht validiert; der Dateipfad entsteht direkt aus `req.id`. | Ein JSON-Import mit `id:"../../../out/PWNED"` schreibt außerhalb des Projekts. `id:"../llr/LLR-0001"` überschreibt eine approved Anforderung, auch per MCP `req_import`. | reproduziert, bestätigt |
| 3 | kritisch | `markdown.rs:72, 342` (+ Aliases, Attribut-Keys) | `id`, `parent`, Aliases und Attribut-Keys werden roh ins YAML-Frontmatter geschrieben → Frontmatter-Injection. | `parent:"X\nstatus: approved"` erzeugt eine zusätzliche Zeile `status: approved` und umgeht damit die Draft-Regel für MCP (LLR-0048). | reproduziert, bestätigt |
| 4 | kritisch | `req_cli/src/hooks.rs:154, 192`; `engine.rs:1176` | `req check` liest Anforderungen und Code-Referenzen nur aus dem Cache; die von `req ci` erzeugten Vorlagen rufen vorher kein `req scan` auf. | In einem frischen Clone mit fehlender LLR-Implementierung liefert `req check --strict` „All checks passed“, rc=0. Das CI-Gate ist wirkungslos. (Die CI dieses Repos scannt vorher und ist nicht betroffen.) | reproduziert, bestätigt |
| 5 | hoch | `engine.rs:624-700`, `cache.rs` `insert_code_ref` | `scan` ohne `--clear` entfernt keine veralteten Code-Refs und VERIFIES-Links; Code-Refs werden bei jedem Scan dupliziert. | REQ-Tag entfernt, Testdatei gelöscht, `req scan` → `coverage` meldet weiter 100 % implementiert und getestet. | reproduziert, bestätigt |
| 6 | hoch | `downstream.rs:166-176, 407`; `trace.rs:84` | Bei gesammelten Bundles wird der Namespace der Requirement-IDs nicht geprüft; `with_external` überschreibt vorhandene IDs. | Ein Bundle mit `{"id":"HLR-0001","title":"HIJACKED"}` ersetzt nach `req collect` die lokale HLR-0001 in trace, coverage und gaps. | reproduziert |
| 7 | hoch | `req_mcp/src/server.rs:339`; `engine.rs` (publish) | `publish` (`output`) akzeptiert beliebige Pfade. | MCP `req_publish` mit `output:"requirements/hlr/HLR-0001.md"` überschreibt eine approved Anforderung mit Bundle-JSON; ein absoluter Pfad schreibt außerhalb des Projekts. | reproduziert |
| 8 | hoch | `engine.rs:1848-1890` (`migrate`) | Migrate serialisiert jede Datei neu, auch per MCP, und verliert dabei Daten. | Unbekannte Frontmatter-Felder verschwinden, `status: aproved` wird still `draft`, CRLF wird LF, `tool_version` wird gesetzt (handgeschriebene Dateien bestehen danach die Provenienz-Prüfung). `check --diff` meldet keine Entscheidung. | reproduziert, am Code bestätigt |
| 9 | mittel | `engine.rs:434` (`store_requirements` aus `import_drafts`) | Ein MCP-Re-Import eines Drafts stempelt die `parent_hashes` neu, bestätigt also Links. | Eine Suspect-LLR wird unverändert per `req_import` importiert → Suspect-Gap verschwindet. Das entspricht `confirm`, das per MCP verboten ist. | reproduziert |
| 10 | mittel | `approvals.rs:173` (`&s[..12]`), `diff.rs:237` | Byte-Slicing auf nicht vertrauenswürdigen Strings. | Bundle-`commit` = `"aaaaaaaaaaaébbbb"` → `req collect` bricht mit Panic ab (Exit 101), auch per MCP. | reproduziert |
| 11 | mittel | `upstream.rs:190-205` vs. `markdown.rs:469` | `hash_tree` folgt keinen Symlinks, `read_tree` schon. | Ein Symlink in `external/TOP/` auf eine fremde Datei: `check` meldet ok, `trace TOP:HLR-0099` zeigt die eingeschleuste Anforderung. | reproduziert |
| 12 | mittel | `cache.rs` (keine Transaktion), `engine.rs:624` | `scan --clear` und `upsert` laufen ohne Transaktion; parallele Leser sehen einen Zwischenstand. | Während eines `scan --clear` liefert `req --wait 30 coverage` 15-mal `llr_implemented: 0` statt 30. | reproduziert |
| 13 | mittel | `scanner.rs:112` | Eine nicht UTF-8-kodierte Quelldatei bricht den gesamten Scan ab, ohne den Dateinamen zu nennen. | `src/latin.c` mit Latin-1-Kommentar → „IO error: stream did not contain valid UTF-8“, keine Refs. | reproduziert |
| 14 | mittel | `cache.rs` `insert_code_ref`, `trace.rs` `code_refs_undefined` | Tags auf unbekannte IDs werden nur von `scan` gewarnt; `check`/`gaps` sehen sie nie (toter Code). | `// REQ: LLR-9999` → `req check`: „All checks passed“. | reproduziert |
| 15 | mittel | `markdown.rs:463` `read_tree`, `engine.rs:732` | Doppelte IDs in zwei Dateien werden nicht erkannt; die zuletzt gelesene Datei gewinnt. | Kopie von `LLR-0001.md` mit anderem Titel → keine Warnung, nur eine Version im Cache. | reproduziert |
| 16 | mittel | `req_lib/src/models.rs:16` (`#[default] Approved`) | Ein JSON-Import ohne `status` ergibt `approved` (Markdown ohne Status: `draft`). | `req import x.json` mit Eintrag ohne `status` → `[approved]`. | reproduziert |
| 17 | niedrig | `markdown.rs:345` (`write_file`), JSON-Export | Attribute werden in HashMap-Reihenfolge geschrieben; `format_to_string` sortiert, `write_file` nicht (Logik bereits auseinandergelaufen). | Gleicher Import dreimal → dreimal andere Attributreihenfolge; `export --format json` nicht deterministisch. | reproduziert |
| 18 | niedrig | `upstream.rs:272-283` | `git status --porcelain` ignoriert ausgeschlossene Dateien. | Eine per `.git/info/exclude` ausgeschlossene approved HLR wird gepullt, der Lock meldet „clean“. | reproduziert |
| 19 | niedrig | `cache.rs:170` | `INSERT OR IGNORE INTO schema_version` ohne Schlüssel. | Jedes Öffnen fügt eine Zeile hinzu. | reproduziert |
| 20 | niedrig | `req_host/src/lib.rs:131-139, 223` | Fallback auf den ersten gemergten PR; Reviews ohne Pagination (`per_page=100`). | Ein direkter Push wird als reviewed gemeldet bzw. ein späteres CHANGES_REQUESTED abgeschnitten. | plausibel |
| 21 | niedrig | `upstream.rs:373-438` | Pull über mehrere Ancestors ist nicht atomar. | Kopierfehler bei einem Ancestor → `external/` passt nicht mehr zum Lock (`check` meldet es). | plausibel |
| 22 | niedrig | `req_mcp/src/server.rs` (`input`/`report`/`evidence`) | MCP-Pfadparameter akzeptieren absolute Pfade. | Ein Markdown-„Import“ einer beliebigen Datei mit Frontmatter gibt deren Inhalt zurück. | plausibel |

## Geprüft und unauffällig

- **git-Aufrufe:** Whitelist der Unterbefehle; `validate_ref` blockt führendes `-` und NUL; Pathspecs stehen hinter `--`; `req_host` ruft `gh`/`glab` ohne Shell auf.
- **IDs:** Die Konfigurations-IDs von Up- und Downstream werden validiert; die `files`-Keys im Upstream-Lock verlassen `external/` nicht.
- **Locks und Bundles:** `upstream::verify` erkennt fehlende, zusätzliche und geänderte Dateien sowie Baseline- und Content-Hash. Der Downstream-Lock wird per Hash geprüft. `parse_bundle` verlangt die exakte Version und nutzt `deny_unknown_fields`.
- **Bundle-Determinismus:** sortiert, `/`-Pfade, normalisierte Zeilenenden, keine Zeitstempel.
- **MCP:** `req_create_requirement` (nur Draft, kein Überschreiben); `req_remove` prüft den Status auch mit `force`; `req_import_ai` validiert und erzwingt Draft; kein `confirm`, kein Netzwerkzugriff; Engine-Zugriffe laufen über einen Mutex.
- **Parent-Zyklen** terminieren in trace, impact und check; die Namespace-Kanonisierung ist korrekt.
- **Suspect-Hash** normalisiert CRLF und Checkboxen; die Entscheidungserkennung in `diff` ist vollständig.
- **Lock-Konflikte:** `req` ohne `--wait` scheitert sauber mit `DatabaseLocked`.

## Behebung

| PR | Befunde | Inhalt |
|---|---|---|
| [#28](https://github.com/twuerfl/req/pull/28) | 1, 2, 3, 6, 7, 10, 11, 22 (+17 Writer) | Eingaben absichern (LLR-0049, TST-0053): ID-Validierung, Zielpfade, Frontmatter-Escaping, Bundle-Namespaces, Publish-Ziel, Symlinks, MCP-Pfade |
| [#29](https://github.com/twuerfl/req/pull/29) | 4, 5, 12, 14, 15 | Verlässlichkeit von `check` (LLR-0050, TST-0054): `check` scannt selbst, vollständiger Neuaufbau in einer Transaktion, unbekannte Tags und doppelte IDs gemeldet |
| [#30](https://github.com/twuerfl/req/pull/30) | 8, 9, 13, 16–21 | Datentreue (LLR-0051, TST-0055; LLR-0047/0048): `migrate` behält Zeilenenden und Felder, ungültiger Status ist ein Fehler, MCP-Re-Import bestätigt nichts, MCP-`migrate` nur Vorschau, UTF-8-tolerant, sortierte Attribute, eine Schema-Zeile, ignorierte Upstream-Dateien, Paginierung, gestaffelter Pull |

Zusätzlich beim Beheben aufgefallen (für den Follow-up): Der Scan liest seit jeher jede Datei neu; das Überspringen unveränderter Dateien, das LLR-0033 beschreibt, ist nicht umgesetzt (nur die Hashes werden gespeichert).

Nach dem Merge folgt ein Follow-up-Review.
