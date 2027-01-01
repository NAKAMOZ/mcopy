# Publishing mcopy on Microsoft Store

Microsoft Store handles Windows 11 x64 distribution, signing and updates.
WinGet uses the same product through its `msstore` source. A reservation
alone does not make the app installable.

## Build and check the submission

Install the x64 MSVC build tools, Windows SDK 10.0.22621 or later and the
stable x64 MSVC Rust toolchain. Run these commands at the repository root.

```powershell
cargo test --locked --features microsoft-store
.\scripts\package-store.ps1
```

Upload the **.msix** from `dist\store` or download it from the
[release workflow](https://github.com/NAKAMOZ/mcopy/actions/workflows/release.yml).
Open the run and select **Download MSIX for Partner Center** in the summary
or **partner-center-msix** under **Artifacts**. On a rerun, the publish job
also saves **partner-center-msix-attempt-N** for the current attempt.
Artifacts are retained for 90 days. Extract the ZIP before uploading.
The unsigned MSIX stays out of GitHub Release assets.
This package is unsigned for Store submission. Microsoft signs it after
certification. Keep local certificates, Inno Setup and the separate sparse
package out of this process.

The Store reads the supported languages from the packaged manifest. Keep
`en-US` first in `packaging/windows/store/AppxManifest.xml` and add one
resource language per translation in `locales/`. Packaging checks the result.
Store listing translations are separate. Import the UTF-8 CSV with one
column per locale via **Store listings → Import listings → Import .csv**
when reusing existing Partner Center image URLs.

The script checks the package family and SID against the reserved identity,
builds the Store executable and Explorer DLL, activates the COM classes in
a test host and uses MakeAppx validation. It also checks the archive for the
execution alias, Explorer registrations and required payload. The Store
provides the declared Visual C++ runtime dependency.

| Partner Center field | Expected value |
| --- | --- |
| Product ID | `9PNT1QPQSQBJ` |
| Package identity | `NevzatELKKANAT.mcopy` |
| Publisher | `CN=8BA7720E-C36C-4F51-8B25-BB1B1C58881B` |
| Publisher display name | Nevzat ÇELİKKANAT |
| Package family | `NevzatELKKANAT.mcopy_c50wd2bnj9knr` |

## First submission

1. In Partner Center open **mcopy → Start submission → Packages**.
   Upload the full MSIX and review the parsed identity, architecture,
   package version and capability warnings.
2. Choose markets, pricing, visibility and release timing. Use a public
   listing in the intended markets for public WinGet discovery.
3. Complete Properties and Age ratings. Provide a support contact. Enter the
   reviewed [privacy notice](PRIVACY.md) as plain text if the form offers
   this option or supply a public URL that works when signed out.
   See [Microsoft's support info guidance](https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/support-info).
4. Complete the English (United States) listing. To import text and PNGs
   together, use **Store listings → Import listings → Import folder**.
   Select the folder named in the CSV image paths. Keep the exported
   field names, IDs and types intact. Preview each screenshot after import.
   See [Microsoft's import guide](https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/import-and-export-store-listings).
5. Review the capability justification and certification notes below.
   Run [the installed-package checks](VALIDATION.md) on a clean test account.
   Resolve Partner Center warnings before submitting for certification.

### Suggested listing

**Short description**

Copy files and folders from File Explorer with a progress window, pause and
resume controls, and a choice when names collide.

**Description**

Select files or folders, right-click and choose Copy with mcopy. Open the
destination folder and choose Paste with mcopy. Follow progress in a separate
window, pause the transfer, or cancel it. When an item already exists, choose
whether to overwrite it, skip it or keep both copies. You can apply the same
choice to the remaining conflicts. Terminal users can also run mcopy with
source and destination paths.

### Restricted capability justification

mcopy is a native Rust desktop application. It needs `runFullTrust` to run
its Win32 progress and conflict dialogs, handle user-selected paths via its
File Explorer COM extension and use desktop file APIs to copy files and
folders with the signed-in user's permissions. It runs at medium integrity.
The Store package declares its Explorer commands and command-line alias.
It performs no self-installation, elevation or in-app software updates.

### Certification notes

Launch mcopy from Start to view instructions. Create two test folders and
put a text file in the first one. Right-click it, choose **Copy with mcopy**,
then right-click the background in the other folder and choose **Paste with
mcopy**. Explorer may group commands under mcopy. Repeat the operation to
test the conflict dialog. Select **Keep Both** to retain both files. Try
`mcopy --help` in a new terminal. No app account is required.

## Updates and WinGet

Increase the three-part Cargo version, update Cargo.lock and the changelog,
then rebuild. The Store version uses `(major + 1).minor.patch.0` so the first
component is positive and the fourth is reserved. For example, 0.3.1 maps
to 1.3.1.0 and 0.3.2 to 1.3.2.0. Keep the same identity and upload the new
package in a new submission on the existing product. The release workflow
prepares this file. Publishing a tag alone does not publish a Store update.

Once the submission is live, check the listing and install on a clean machine.

```powershell
winget show --id 9PNT1QPQSQBJ --source msstore --exact
winget install --id 9PNT1QPQSQBJ --source msstore --exact
Get-AppxPackage -Name NevzatELKKANAT.mcopy | Select-Object PackageFamilyName, Version, SignatureKind
```

Store settings and device policy control automatic updates. Customers can
also use the Store's update page. Existing standalone installations require
a one-time uninstall and Store install. Remove the old copy first to avoid
duplicate Explorer commands.

See Microsoft's [package requirements](https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/app-package-requirements),
[Store distribution guide](https://learn.microsoft.com/windows/apps/package-and-deploy/choose-distribution-path)
and [WinGet install command](https://learn.microsoft.com/windows/package-manager/winget/install).
