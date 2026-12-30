# Run the daemon on TrueNAS

On TrueNAS, irsync runs as an app: the daemon and the
[web admin panel](web-admin-panel.md), in one container. You set it up in the
TrueNAS web interface and need no shell. It takes about ten minutes.

These steps were tried on TrueNAS 27 on a 64-bit Intel or AMD machine. Names of
buttons may differ a little in other versions. TrueNAS CORE can't run
containers, so they don't work there.

You need irsync newer than `0.1.0-beta.12`, on the NAS and on your computer.

## 1. Make the storage

irsync needs three places to keep things: `config` for its settings and keys,
`state` for its index and interrupted syncs, and a dataset for your files, here
`photos`.

1. On **Datasets**, select your pool and choose **Add Dataset**. Name it
   `irsync` and take the preset **Generic**.
2. Select `irsync` and add three datasets inside it the same way: `config`,
   `state` and `photos`, all **Generic**.
3. Select `irsync` again and choose **Edit** on the **Permissions** card. Set
   **User** and **Group** to `apps`, and tick **Apply User** and **Apply
   Group**.
4. Tick **Apply Permissions Recursively**, confirm, tick **Apply permissions to
   child datasets**, and save.

`apps` is the user TrueNAS runs apps as. Step 4 gives everything below the
dataset you selected to that user, so make sure it is the new, empty `irsync`
and not your pool.

Take **Generic**, not **Apps**. The **Apps** preset adds an access list, and
irsync has not been tried with it. irsync refuses keys that other users may
read (see [File permissions](../reference/configuration.md#file-permissions)).

## 2. Install the app

1. Open **Apps**. If TrueNAS has no pool for apps yet, choose one under
   **Configuration → Choose Pool**, and wait until the apps service runs.
   Without a pool, **Custom App** stays greyed out.
2. Choose **Discover Apps**, then **⋮ → Install via YAML**.
3. Name the app `irsync` and paste this:

   ```yaml
   services:
     irsync:
       image: ghcr.io/irsync-dev/irsync:VERSION
       user: "568:568"   # the user "apps" on TrueNAS
       network_mode: host
       restart: unless-stopped
       volumes:
         - /mnt/POOL/irsync/config:/config
         - /mnt/POOL/irsync/state:/state
         - /mnt/POOL/irsync/photos:/data/photos
   ```

4. Put in the name of your pool for `POOL`, three times, and for `VERSION` the
   newest [release](https://github.com/irsync-dev/irsync/releases), without
   the `v`. Then save.

Keep the number in `user`: the image does not know the name `apps`.

The container sees only the folders under `volumes`, nothing else on the NAS.

## 3. Open the panel

1. On **Apps**, select `irsync` and open its log. Find these lines:

   ```text
   panel: Finish setup at https://mynas:8443/
   panel:   one-time code: 4F7K-92QD
   panel:   certificate:   SHA-256 3A:9C:...:E1
   ```

2. In your browser, open that address. If the name does not work, use the
   address you open TrueNAS with, as in `https://192.168.1.10:8443/`.
3. The browser warns about the certificate, since irsync made it itself. Go on
   only if its SHA-256 fingerprint is the one in the log.
4. Enter the one-time code and choose a password of at least 12 characters. If
   the log shows more than one code, take the newest.

[Manage a server with the web admin panel](web-admin-panel.md#2-the-first-visit)
says more about the first visit.

## 4. Share the folder

On **Folders**, under **Share a folder**, enter `/data/photos` and choose **Share
the folder**. Devices know it as `photos`.

## 5. Connect your computer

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

The files are in the dataset `photos` on the NAS and belong to the user `apps`.

## Share another folder

The panel cannot make a new folder yet
([#1354](https://github.com/irsync-dev/irsync/issues/1354)). To share another
one:

1. Add a dataset inside `irsync`, such as `music`. Select `music` itself, choose
   **Edit** on its **Permissions** card, set **User** and **Group** to `apps`,
   tick **Apply User** and **Apply Group**, and save.
2. Edit the app and add a line under `volumes`:
   `- /mnt/POOL/irsync/music:/data/music`.
3. Share `/data/music` in the panel.

Do not repeat step 1 on `irsync` once the app has run. Saving permissions
recursively also opens irsync's keys to other users, and irsync then refuses to
start.

## Share a folder you already have

Say your photos are in `/mnt/POOL/home/anna/MyPhotos` and belong to the TrueNAS
user `anna`. irsync can sync them where they are. The app then has to run as
`anna`, so that it may read and write there and new files belong to `anna` too.
The app runs as one user, so this works for all folders of one user.

You change the permissions of irsync's own datasets only, never those of your
folder. Take a snapshot of the dataset your folder is in first: a sync can
overwrite files.

1. Look up two numbers: the **UID** of `anna` under **Credentials → Users**, and
   the **GID** of `anna`'s primary group under **Credentials → Groups**. Here
   both are `3000`.
2. On **Apps**, stop `irsync`.
3. On **Datasets**, select `config` inside `irsync` and choose **Edit** on the
   **Permissions** card:
   - Set **User** and **Group** to `anna` and `anna`'s group, and tick **Apply
     User** and **Apply Group**.
   - Under **Access Mode**, untick everything for **Group** and **Other**. Leave
     all three ticked for **User**.
   - Tick **Apply Permissions Recursively**, confirm, and save.
4. Do the same for `state`. If you still use `photos`, do it there too.
5. Edit the app. Change the `user` line and add your folder under `volumes`:

   ```yaml
       user: "3000:3000"   # UID:GID of anna
       volumes:
         - /mnt/POOL/irsync/config:/config
         - /mnt/POOL/irsync/state:/state
         - /mnt/POOL/irsync/photos:/data/photos
         - /mnt/POOL/home/anna/MyPhotos:/data/MyPhotos
   ```

   Save, and start the app if it does not start by itself.
6. In the panel, share `/data/MyPhotos`, and give your computer access to it.
   Your devices stay paired.
7. Try it with one small file:

   ```sh
   irsync -rltv test.txt myserver:MyPhotos/
   irsync myserver:MyPhotos/
   ```

**If the folder has an access list** (its **Permissions** card shows a list of
entries), `anna` needs to be the owner or have an entry of their own that allows
changes. An entry for a group counts only if it is the group in the `user` line:
the app does not get `anna`'s other groups. Sync with `-rltv` as above, not
`-av`: `-a` also copies the permissions of each file, which can clash with the
list. irsync does not copy access lists.

## Update

Edit the app, put the new version in the `image` line and save. Your settings,
keys and files are in the datasets, so no device has to pair again. When the
[changelog](https://github.com/irsync-dev/irsync/blob/main/CHANGELOG.md) says
that both ends need the new version, update your computers too.

## Remove it

Delete the app. Your files stay in the dataset `photos`.

To remove everything, delete the dataset `irsync` too. **This also deletes the
files you synced to `photos`.**

## When something goes wrong

- **The log says "going on without mDNS".** TrueNAS keeps the port that mDNS
  uses to itself. That is fine: your devices then find the NAS with irsync's
  other lookups, which need the internet. You can ignore the warning.
- **The panel does not open.** Look in the log for an error about port 8443:
  another app may use it.
- **The log says that a folder is not mounted, or permission is denied.** Compare
  the paths under `volumes` with your datasets, and check that the
  **Permissions** card of each shows the user and group from the `user` line,
  `apps` unless you changed it.
- **The log says that a file "is open to other users".** Permissions were saved
  recursively on irsync's datasets. Stop the app, then do step 3 of
  [Share a folder you already have](#share-a-folder-you-already-have) for
  `config` and `state`, with the user the app runs as.

## See also

- [Run the daemon in a container](run-in-a-container.md): what is in the image,
  its tags, and how to verify it.
- [Manage a server with the web admin panel](web-admin-panel.md).
