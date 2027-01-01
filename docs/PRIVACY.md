# mcopy privacy notice for Microsoft Store

This notice applies to the Microsoft Store edition of mcopy published by
Nevzat ÇELİKKANAT. The app works without an mcopy account. It does not
send your files, clipboard, logs or usage analytics to the developer.

## Files and clipboard

mcopy reads the files and folders you select and writes copies to the
destination you choose. Your selection may include a network share or a
cloud-synced folder. The services you use for those locations can process
the copied files under their own policies.

The app stores the selected paths and copy session information locally so
that Paste can use them. It also writes the paths as text to the Windows
clipboard. Other applications, clipboard history and cross-device clipboard
sync may have access to that text depending on your Windows settings.
A successful paste consumes the selection. Use `mcopy clear` to clear the
active selection manually. Manage clipboard history separately in Windows.

Each waiting Paste keeps its source paths, target and conflict decisions in
the running process. Local queue files contain temporary job identifiers
and their order. Removing a waiting job releases its ticket. If a process
exits unexpectedly, the next queue operation drops stale identifiers.

## Preferences and optional history

The app stores language, speed limit, output verification and history
preferences in the user's local `settings.json`. Use `mcopy settings` to
inspect them or `mcopy settings reset` to restore defaults. The Explorer
extension reads the language preference to display menu labels.

Copy history is **off by default**. Enable it with `mcopy history on` or
use `--history` for a single transfer. The local `history.json` records
the time in UTC, operation type, elapsed milliseconds and whether the
command succeeded. It contains no filenames, paths, file contents or error
text. Reading or adding entries removes records aged 30 days or more and
keeps at most the latest 100. Until the next read or write, older entries
may remain on disk.

Use `mcopy history` to review entries, `mcopy history off` to stop adding
them, `--no-history` to skip one transfer and `mcopy history clear` to
delete all entries. Resetting preferences leaves saved history in place.
Clearing history leaves files, the clipboard, active and waiting copies,
recovery records and diagnostic logs untouched.

## Optional recovery

Direct copies started with `--resumable` store source and destination paths,
conflict policy, sizes, timestamps, SHA-256 digests, temporary file identity
and progress in the current user's local application data. A partial file
lives beside its destination. Completed copies, explicit cancellation and
`mcopy recover discard` clear the recovery record and partial file. An
interruption or error can leave both in place until you resume or discard.
Discard before uninstalling if you want the partial output removed.

## Diagnostics and updates

Local diagnostic logs may include paths and error details. The app rotates
the log and keeps one backup. You can disable logging by setting the
`MCOPY_LOG` environment variable to `off`. App data and logs normally reside
in the package's LocalState folder. Uninstalling mcopy removes package data
from that account. Files copied to your chosen destinations remain there.

The Microsoft Store manages installation and updates. The Store build has
no GitHub update check. Windows and Microsoft Store services are covered by
the [Microsoft Privacy Statement](https://privacy.microsoft.com/privacystatement).

## Contact

Use the publisher support contact on the
[mcopy Store listing](https://apps.microsoft.com/detail/9PNT1QPQSQBJ).
You can also ask general questions on the
[project issue tracker](https://github.com/NAKAMOZ/mcopy/issues).
Issues are public. Remove personal details and file paths before posting.
