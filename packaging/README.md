# Windows distribution without a code signing certificate

Two ways that avoid the SmartScreen warning of an unsigned `.exe`:

## Microsoft Store (MSIX)

The Store signs the package with Microsoft's certificate, so it needs no certificate of ours.

- **Package:** every release build produces it as the workflow artifact `msix-win32-x64` (30 days).
  - It is built by `scripts/msix-pack.ps1` from `packaging/msix/AppxManifest.xml.in` and `packaging/msix/Assets/`.
  - It is unsigned and only meant for uploading to Partner Center.
  - The version is mapped to four numbers: `0.1.2612085` → `1.2612.805.0`.
- **One-time setup:**
  1. Create a free individual developer account in [Partner Center](https://partner.microsoft.com/dashboard). Identity check with ID and selfie.
  2. Reserve the app name, e.g. "K-LANI DirectorySize".
  3. Under *Product identity*, copy the values into these GitHub repository variables (Settings → Secrets and variables → Actions → **Variables**):

     | Variable | Partner Center field | Example |
     |---|---|---|
     | `MSIX_IDENTITY_NAME` | Package/Identity/Name | `12345KLANI.K-LANIDirectorySize` |
     | `MSIX_PUBLISHER` | Package/Identity/Publisher | `CN=…GUID…` |
     | `MSIX_PUBLISHER_DISPLAY` | Package/Properties/PublisherDisplayName | `K-LANI` |
     | `MSIX_DISPLAY_NAME` | the reserved name | `K-LANI DirectorySize` |

  4. Run a release build, download `msix-win32-x64`, and upload the `.msix` in the submission. It declares the restricted capability `runFullTrust`, which all classic desktop apps need. Explain it in the submission notes: "desktop app that reads folder sizes and manages files".
- **Try it locally before submitting:**
  1. Turn on Windows Developer Mode.
  2. Unzip the `.msix` into a folder (it is a zip).
  3. Run `Add-AppxPackage -Register <folder>\AppxManifest.xml`.
- **Limits of the Store build** (the same as TreeSize's Store version):
  - **Explorer menu:** Windows keeps a Store app's registry writes private. The settings checkbox therefore saves `k-dirsize-explorer-menu-add.reg` to Downloads, and a double-click on it applies the entry.
  - **NTFS file table mode:** it needs administrator rights. Without them the normal fast scan runs.

## winget

`winget` installs do not get the download mark that triggers SmartScreen.

- **Manifests:** generate them for a release with:

  ```bash
  scripts/winget-manifest.sh 0.1.2612085 SHA256SUMS.txt packaging/winget
  ```

- **Check them on Windows:**
  1. `winget validate --manifest packaging\winget\manifests\k\KLANI\DirectorySize\<version>`
  2. `winget install --manifest <same dir>`
- **Submit:** copy the folder into a fork of [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) and open a pull request. Later versions can be submitted the same way, or with `wingetcreate update`.
