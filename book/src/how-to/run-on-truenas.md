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
   panel: Finish setup at https://mynas:8733/
   panel:   one-time code: 4F7K-92QD
   panel:   certificate:   SHA-256 3A:9C:...:E1
   ```

2. In your browser, open that address. If the name does not work, use the
   address you open TrueNAS with, as in `https://192.168.1.10:8733/`.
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

Say your photos are in a dataset of their own, `/mnt/POOL/home/anna/MyPhotos`.
irsync can sync them where they are. It still runs as `apps`, and you let `apps`
into that one dataset.

1. Take a snapshot of the dataset `MyPhotos`.
2. On **Datasets**, select `MyPhotos` itself, not a dataset above it, and choose
   **Edit** on the **Permissions** card. You should see a list of entries. If you
   see boxes for **Read**, **Write** and **Execute** instead, the dataset has no
   access list, and these steps do not fit it.
3. Choose **Add Item** and set:
   - **Who** to **User**, **User** to `apps`, and **ACL Type** to **Allow**.
   - **Permissions** to **Basic**, then **Read** or **Modify**, see below.
   - **Flags** to **Basic**, then **Inherit**.
4. Tick **Apply permissions recursively**, so that the files already there get
   the entry too. Every file below then gets the list you see, in place of any
   permissions of its own.
5. Save. If TrueNAS warns that `apps` cannot traverse to the dataset, choose
   **Save Anyway**: the container gets the folder directly.
6. Edit the app and add a line under `volumes`:
   `- /mnt/POOL/home/anna/MyPhotos:/data/MyPhotos`.
7. In the panel, share `/data/MyPhotos` and give your computer access to it.
8. Try it with one small file before you sync everything.

**Read** is enough to copy from the NAS to other devices. irsync then cannot
change anything in the folder.

**Modify** is for copying to the NAS too. Files that irsync writes belong to
`apps`, and `anna` may not be able to edit them. irsync may also end with
"Operation not permitted" for folders that were there before, since only their
owner may set their date. The files in them are copied all the same.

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
- **The panel does not open.** Look in the log for an error about port 8733:
  another app may use it. To give the panel another port, add this line below
  `image` in the app's YAML, and open the panel at that port:
  `command: ["serve", "--setup", "-vv", "--panel-listen", "8734"]`
- **The log says that a folder is not mounted, or permission is denied.** Compare
  the paths under `volumes` with your datasets, and check that the
  **Permissions** card of each dataset inside `irsync` shows `apps` as user and
  group.
- **The log says that a file "is open to other users".** Permissions were saved
  recursively on irsync's datasets. Stop the app. Edit the permissions of
  `config`: under **Access Mode**, untick everything for **Group** and **Other**,
  tick **Apply Permissions Recursively**, and save. Do the same for `state`, then
  start the app.

## See also

- [Run the daemon in a container](run-in-a-container.md): what is in the image,
  its tags, and how to verify it.
- [Manage a server with the web admin panel](web-admin-panel.md).
