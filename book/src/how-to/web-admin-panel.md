# Manage a server with the web admin panel

The web admin panel is an app in your browser that manages a server's
daemon: share folders, connect new devices, and see and change what each
device may use. It runs on the server beside the daemon, and you reach it
from any browser that can reach the server. Nothing needs installing on
the machine you use it from.

The panel can do what [`irsync remote`](remote-admin.md) does from a
client, for someone who would rather click than type. This guide calls it
the panel for short. Its command is `irsync web-admin`.

## 1. Set it up on the server

On the server, as the account the daemon runs as (never root):

```sh
irsync setup --daemon=yes --web-admin=yes
```

This sets up the daemon, if it isn't set up yet, and then the panel:

- It makes the panel's own key and lets that key manage the daemon, as a
  client named `web-admin` with `admin = "rw"`.
- It makes a self-signed certificate, so the browser and the panel talk
  over HTTPS.
- It starts the panel as a user service beside the daemon's: a systemd
  service on Linux (`irsync-web-admin`), a launchd agent on macOS
  (`org.irsync.web-admin`).

It ends with where to finish the setup:

```text
Finish setup at https://myserver:8443/
  one-time code: 4F7K-92QD
  certificate:   SHA-256 3A:9C:...:E1
```

Keep these lines at hand for the first visit. Lost them before you set a
password? `irsync setup --web-admin=yes` restarts the panel and prints new
ones; the old code no longer works.

With no service manager, or with `--no-service`, setup doesn't start the
panel: run `irsync web-admin` yourself, and it prints the same lines. In a
container, see [Run the daemon in a container](run-in-a-container.md).

## 2. The first visit

Open the address from step 1 in a browser. The panel listens on port 8443,
on every address of the server.

1. **The browser warns about the certificate**, since irsync made it
   itself and no authority signed it. Open the certificate's details in
   the browser and compare its SHA-256 fingerprint with the one setup
   printed. If they match, this is your server's panel: accept the
   certificate. If they don't, stop: something else is answering at that
   address.
2. **Finish setting up.** Enter the one-time code, then choose a password
   of at least 12 characters.

From then on the panel asks for the password. A login lasts up to 12 hours
without use, and ends when the panel restarts. After a wrong code or
password, your address has to wait before its next try: 1 second, then 2,
4 and so on, up to an hour.

Forgot the password? On the server, run:

```sh
irsync setup --reset-web-password
```

It restarts the panel and prints a new one-time code. Then visit the panel
as the first time.

## 3. Share a folder

On **Folders**, under **Share a folder**:

1. Type the folder's path on the server, such as `/srv/photos` or
   `~/Photos`, or choose **Pick a folder…** to browse the server's folders.
2. Give it a name, or leave the name empty to use the folder's own. Devices
   use this name, as in `myserver:photos`.
3. Choose **Share the folder**.

The new folder appears under **Shared folders**. There you can:

- make it **Read-only**, so devices can copy from it but not change it;
- turn on **Index when the daemon starts**, so files that are already
  there are reused instead of sent again (see
  [Seed the index](seed-the-index.md));
- choose under **Who may use it** which devices may read it, or read and
  write it;
- rename it, or **Stop sharing** it. The files stay where they are.

The panel offers only folders the daemon's account may use. In a
container, it offers only the folders mounted from the host.

## 4. Connect a device

A new device connects with a one-time code that you make in the panel. The
code gives that device the folders you pick, and nothing more.

On **Connect a device**:

1. Choose **Make a code**.
2. Under **Folders for the new device**, give the device access to each
   folder it needs: read only, or read and write.
3. Choose how long **The code works for**: 1 hour, 1 day or 7 days.
4. Choose **Make the code**.

The panel shows the code once, with the command to run on the new device.
Send it to the person who has that device, any way you like. Anyone who has
the code can use it, once, so send it to that person only.

On the new device, make a client key if it has none, then pair with the
code, and give the server a name to use:

```sh
irsync setup --client=yes --daemon=no
irsync pair --code irsync-aeaqcabpd2jy7bdtz4sk4p6vfgjd... myserver
```

```text
irsync: pairing with 1a38e2fcee by invite code
irsync: paired with myserver, which knows this machine as myclient
irsync:   myserver:photos (rw)
```

The device can sync at once:

```sh
irsync -av ~/Photos/ myserver:photos/
```

**Open codes** lists the codes not used yet, with who made each and when it
runs out; cancel one there. A code is gone once it is used, cancelled or
past its time. [Pair a new device with a code](pair-with-a-code.md) says
more about codes, and what happens when one is refused.

## 5. See and change devices

**Devices** lists every device the server knows, with its id and the
folders it may use. For each device you can:

- give it access to every shared folder (**Every folder**), also those
  shared later, or to **Any path** on the server, when the daemon allows
  that;
- give it **Admin**, so it may manage the server too: read only to see the
  settings, read and write to change them, as the panel does;
- rename it, or **Remove** it. A removed device can no longer reach the
  server, and loses its access to folders. To connect it again, make a new
  code.

The panel's own entry is marked **This web admin**. The panel can't remove
it or take away its admin rights, since it manages the server with them.

## 6. Index a folder

**Indexing** starts indexing a shared folder now, and shows how the latest
run of each folder went. A run goes on when you close the page. See
[Seed the index](seed-the-index.md) for what the index is for.

## Who can reach the panel

The panel listens on every address of the server. Anyone who can reach
port 8443 sees its login page, and whoever has the password can manage the
server, and read and change every file the daemon's account can. So:

- Keep port 8443 closed to the internet. The panel is for your own network.
- To listen on one address only, set it in the config and restart the
  panel:

  ```sh
  irsync config set web_admin.listen 192.168.1.10:8443
  systemctl --user restart irsync-web-admin
  ```

  On macOS, restart it with
  `launchctl kickstart -k gui/$(id -u)/org.irsync.web-admin`.

- Choose a password you use nowhere else.

The [threat model](../explanation/threat-model.md) says what the panel's
login protects and what it doesn't.

## Read its log

Where the panel's log is depends on how it runs:

| How it runs | To follow its log |
| --- | --- |
| systemd user service (Linux) | `journalctl --user -u irsync-web-admin -f` |
| launchd agent (macOS) | `tail -f ~/.local/state/irsync/web-admin.log` |
| Started by you | It prints to the terminal. |

## Remove it

```sh
irsync setup --web-admin=no
```

This stops the panel and removes its service, its key, its password, its
certificate and its `web-admin` entry on the daemon. The daemon, its
folders and its devices stay as they are.

## See also

- [`irsync web-admin`](../reference/command-line.md#irsync-web-admin) and
  [`irsync setup`](../reference/command-line.md#irsync-setup) in the
  command-line reference.
- [Manage a server from your client](remote-admin.md): the same changes from
  the command line.
- [Pair a new device with a code](pair-with-a-code.md).
