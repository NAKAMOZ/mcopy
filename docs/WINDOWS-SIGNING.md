# Standalone Windows signing for mcopy

[Microsoft Store](MICROSOFT-STORE.md) is the default Windows distribution
channel. Store submissions need no local certificate or Inno Setup.
The following instructions apply only to the optional standalone installer.
To include it in GitHub Releases, set the repository variable
`MCOPY_STANDALONE_WINDOWS` to `true` after configuring signing. With the
default settings GitHub Actions only prepares the Windows MSIX for upload.

If you already have an exportable certificate, the optional installer workflow
accepts the GitHub secrets `MCOPY_SIGNING_PFX` (base64 PFX) and
`MCOPY_SIGNING_PASSWORD`. Set `MCOPY_TIMESTAMP_URL` to the RFC 3161 timestamp
URL and leave `MCOPY_WINDOWS_SIGNING` unset for this mode.

## Local builds

The local route uses an existing personal code signing certificate named
`CN=mcopy Local Test`. Its public certificate must already be in the machine's
`TrustedPeople` store. The build scripts never install certificates or modify
trust settings. Keep the private key on the development computer.

```powershell
.\scripts\package-windows.ps1 -LocalTest
Get-AuthenticodeSignature .\dist\local-test\*.exe |
    Select-Object Status, Path, @{Name='Publisher'; Expression={$_.SignerCertificate.Subject}}
```

The output belongs in `dist/local-test`. Do not publish it. Windows trusts
other packages signed by that key on the same computer while this trust
entry exists. See [Microsoft's guidance on test certificates](https://learn.microsoft.com/windows/apps/dev-tools/winapp-cli/security).
For cleanup, run the installed test build's `mcopy shell-uninstall` before
switching publishers. Uninstall the test build and remove its specific public
certificate in **certlm.msc → Trusted People → Certificates** after matching
the thumbprint with the installer. Leave unrelated certificates untouched.

## SignPath Foundation application

[Apply for an open source subscription](https://signpath.org/apply) after
reviewing the [eligibility and approval rules](https://signpath.org/terms).
Approval is up to the Foundation. The maintainer must confirm ownership,
supply contact details and identify the authors, reviewers and signing
approvers. Use the following project information for the application.

| Field | Project information |
| --- | --- |
| Project | mcopy |
| Repository | https://github.com/NAKAMOZ/mcopy |
| License | [MIT](../LICENSE) |
| Downloads | [GitHub Releases](https://github.com/NAKAMOZ/mcopy/releases) |
| Build | GitHub-hosted Windows runner, Cargo, MSVC, Windows SDK and Inno Setup |
| Signing scope | mcopy.exe, mcopyExplorer.dll, the external-location mcopy.msix and the x64 setup executable |

**Suggested project description**

mcopy is a desktop utility that copies files and folders from the file
manager or command line. The Windows version includes an Explorer extension,
a progress window and controls for resolving file name conflicts. We seek
signing for our own Windows binaries, the sparse MSIX that registers the
extension and the Inno Setup installer. We build them from the public
repository on GitHub-hosted runners.

**Review before applying**

Document who can approve releases and publish the required signing policy
and privacy disclosure. The application keeps its copy list and logs locally.
A bare launch can check GitHub Releases once a day using a request that
includes the app version. Downloads use GitHub when the user accepts an
update. Review [the update code](../src/update) and GitHub's
[privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement)
when preparing the disclosure. Confirm any required changes with SignPath
before claiming the project is enrolled.

## Configure the release after approval

1. Connect the approved project to GitHub using the
   [SignPath GitHub integration](https://docs.signpath.io/trusted-build-systems/github).
   Use GitHub-hosted builds and require review before release signing.
2. Create the artifact configurations `mcopy-app` from
   [signpath-app.xml](../packaging/windows/signpath-app.xml) and `mcopy-setup`
   from [signpath-setup.xml](../packaging/windows/signpath-setup.xml).
   Validate the templates in SignPath and authorize both on the release
   signing policy. The workflow passes the Cargo version without the tag's
   leading `v`.
3. Configure GitHub Actions under **Settings → Secrets and variables → Actions**.

| Type | Name | Value |
| --- | --- | --- |
| Secret | `SIGNPATH_API_TOKEN` | Token for a SignPath submitter with access to the project and policy |
| Variable | `SIGNPATH_ORGANIZATION_ID` | Assigned organization ID |
| Variable | `SIGNPATH_PROJECT_SLUG` | Assigned project slug |
| Variable | `SIGNPATH_SIGNING_POLICY_SLUG` | Approved signing policy slug |
| Variable | `SIGNPATH_PUBLISHER` | Exact subject from the signing certificate, including the full distinguished name |
| Variable | `MCOPY_WINDOWS_SIGNING` | Set to `signpath` last to enable this mode |

The [release workflow](../.github/workflows/release.yml) embeds the approved
publisher in both manifests. It submits the three Windows files, verifies
the returned signatures and publisher, builds the installer and requests a
second signature. Each request waits up to one hour for approval. A failed
request or verification blocks publication. Only the final platform artifacts
are downloaded for release checksums and publication.

Before the first public release, verify the approved configuration on a
test release in a staging repository or a non-publishing workflow. Confirm
installation and removal on a Windows 11 VM without any test certificates.
See the [manual checks](VALIDATION.md).
