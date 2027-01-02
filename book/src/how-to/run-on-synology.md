# Run the daemon on a Synology NAS

On a Synology NAS, irsync installs from Package Center like any other app. The
package runs the daemon and the [web admin panel](web-admin-panel.md) as a user
of its own, `irsync`, never as root, and needs no Docker. It takes about ten
minutes.

The packages are for models with an Intel or AMD processor, on DSM 7 and on
DSM 6.2. Package Center offers irsync only on models it runs on. They come
with releases newer than `0.1.0-beta.12`. Some older models run DSM 6.2 on
Linux 3.10, such as the DS1511+. They need a release with the fix for
[#1420](https://github.com/irsync-dev/irsync/issues/1420).

## 1. Allow packages from irsync

Synology has not checked irsync's packages, so DSM asks you to allow them:

- **DSM 7:** nothing to set up. When you install or update irsync, DSM warns
  that the package is not from Synology. Agree to go on.
- **DSM 6.2:** in Package Center, choose **Settings**, then on **General** set
  **Trust Level** to **Any publisher**, and save.

## 2. Install the package

1. In Package Center, choose **Settings → Package Sources → Add**.
2. Name it `irsync`, and for **Location** enter the address for your DSM:
   - DSM 7: `https://dist.irsync.org/synology/dsm7.json`
   - DSM 6.2: `https://dist.irsync.org/synology/dsm6.json`

   These have stable releases only. For betas too, put `beta/` before the
   file name, as in `https://dist.irsync.org/synology/beta/dsm7.json`.
   Until the first stable release, only the beta addresses have a package.
3. Save, open **Community**, select irsync and choose **Install**.

Package Center then offers each new release as an update. It checks the
source now and then by itself. To look for an update at once, remove the
source in **Settings → Package Sources** and add it again.

To install by hand instead, download
`https://dist.irsync.org/synology/irsync-VERSION-dsm7-x86_64.spk`, with the
newest [release](https://github.com/irsync-dev/irsync/releases) for
`VERSION` and `dsm6` in place of `dsm7` on DSM 6.2. In Package Center,
choose **Manual Install** and select the file. You then install updates the
same way.

## 3. Open the panel

1. Open **irsync** in DSM's main menu, or go to `https://mynas:8733/`.
2. The browser warns about the certificate, since irsync made it itself. Go on
   only if its SHA-256 fingerprint is the one in irsync's log, next to the
   one-time code:

   ```text
   panel: Finish setup at https://mynas:8733/
   panel:   one-time code: 4F7K-92QD
   panel:   certificate:   SHA-256 3A:9C:...:E1
   ```

   On DSM 6.2, Package Center shows this log: select irsync and open its log.
   On DSM 7, read it over SSH:
   `sudo tail -20 /var/packages/irsync/var/irsync.log`.
3. Enter the one-time code and choose a password of at least 12 characters. If
   the log shows more than one code, take the newest.

If DSM's firewall is on, it needs to let port 8733 through: DSM lists it as
"irsync web admin panel".
[Manage a server with the web admin panel](web-admin-panel.md#2-the-first-visit)
says more about the first visit.

## 4. Give irsync a shared folder

irsync may read and write only the shared folders you give its user:

1. In **Control Panel → Shared Folder**, select a folder, such as `photos`,
   and choose **Edit**.
2. On **Permissions**, switch the list to **System internal user** and find
   `irsync`.
3. Tick **Read only** to copy from the NAS to other devices, or **Read/Write**
   to copy to the NAS too, and save.
4. In Package Center, select irsync, choose **Stop**, then **Run**, so that it
   sees its new rights.

Files that irsync writes belong to the user `irsync`. Other users may not be
able to edit them, unless the shared folder's permissions let them.

## 5. Share the folder

In the panel, on **Folders**, choose the folder under **Share a folder**. The
folder picker starts at `/volume1`, where DSM keeps the shared folders, so
`photos` is `/volume1/photos`. Choose **Share the folder**; devices know it
as `photos`.

## 6. Connect your computer

1. In the panel, choose **Make a code** on **Connect a device**. Give the device
   access to `photos`, read and write, and choose **Make the code**.
2. On your computer, with irsync installed, run these with the code from the
   panel:

   ```sh
   irsync setup --client=yes --daemon=no
   irsync pair --code irsync-aeaqcabpd2jy7bdtz4sk4p6vfgjd... myserver
   ```

3. Copy something, then list what is there:

   ```sh
   irsync -av ~/Photos/ myserver:photos/
   irsync myserver:photos/
   ```

## Update

Package Center offers the update; on DSM 7, agree to the warning again. The
settings, keys and state are in `/var/packages/irsync/var` and stay, so no
device has to pair again. When the
[changelog](https://github.com/irsync-dev/irsync/blob/main/CHANGELOG.md) says
that both ends need the new version, update your computers too.

## Move to DSM 7

When you upgrade the NAS from DSM 6.2 to DSM 7, install irsync's DSM 7 package.
It does not bring irsync's keys and settings along. To keep them, copy
`/var/packages/irsync/var` somewhere safe before the DSM upgrade, over SSH as
root. After installing the DSM 7 package, stop irsync, put the copy's contents
into `/var/packages/irsync/var`, give them to the user `irsync`
(`sudo chown -R irsync /var/packages/irsync/var`), and run irsync again.
Otherwise, pair your devices again.

## Remove it

Uninstall irsync in Package Center. Your shared folders and the files in them
stay.

irsync's keys and settings in `/var/packages/irsync/var` may go with the
package. To install it again later without pairing your devices again, copy
that folder somewhere safe first, over SSH as root, and put it back before
irsync's first start.

## When something goes wrong

- **The panel does not open.** Another package may use port 8733, or DSM's
  firewall may block it. irsync's log says so when the port is taken.
- **A folder cannot be read, or the log says permission denied.** Give the user
  `irsync` access to that shared folder (step 4), then stop and run irsync.
- **Package Center cannot run irsync, and the log says "irsync stopped right
  after its start".** The lines above it in the log say why, such as a mistake
  in the config.
- **irsync stops right after it starts, and the log says "getentropy
  failed".** The NAS runs Linux 3.10. You need a release with the fix for
  [#1420](https://github.com/irsync-dev/irsync/issues/1420).
- **The log says several times that "the entropy pool does not have enough
  entropy".** On older models, irsync waits a few seconds at start until the
  system has gathered enough randomness for its keys. Nothing to do.

## See also

- [Manage a server with the web admin panel](web-admin-panel.md).
- [Run the daemon in a container](run-in-a-container.md), for Container Manager
  on DSM.
