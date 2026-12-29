# Send a shoot home from the road

You are travelling with a camera and a laptop, and your photos should be safe
at home before you wipe the memory card. This guide takes them from the card to
your laptop, sends them to a server or NAS at home over whatever wifi there is,
and checks every copy against the card.

You paste a few commands into a terminal. On a Mac, that is the app called
**Terminal**; on Windows, it is **PowerShell**.

The examples call the shoot `lisbon` and the server at home `myserver`.

## Before you leave

Do this at home, where it is easy to fix things.

1. **Set up the server.** It needs irsync and a shared folder called `photos`.
   [Manage a server with the web admin panel](web-admin-panel.md) shows how to
   do that in a browser, and
   [Run the daemon in a container](run-in-a-container.md) is for a NAS. If
   someone else runs the server, ask them.
2. **Install irsync on the laptop.** See
   [Install](../introduction.md#install). You get `fileset`, the tool that
   checks the copies, along with it.
3. **Connect the laptop to the server.** In the panel, under **Connect a
   device**, make a code that lets the laptop read and write `photos`. Then
   paste the code into the second command on the laptop:

   ```sh
   irsync setup --client=yes --daemon=no
   irsync pair --code irsync-aeaqcabpd2jy7bdtz4sk4p6vfgjd... myserver
   ```

4. **Try it from outside.** Connect the laptop to your phone's hotspot, not
   your home wifi, and go through the steps below with a few photos.

## 1. Copy the card

First make a record of the card: a list of every photo with its checksum, a
number that changes when the photo does. Nothing is written to the card.

On a Mac, with a card called `CARD`:

```sh
fileset init --manifest ~/Photos/lisbon.sqlite /Volumes/CARD/DCIM
```

On Linux the card is usually at `/media/$USER/CARD/DCIM`. On Windows, with the
card in drive `E:`:

```powershell
fileset init --manifest $HOME\Photos\lisbon.sqlite E:\DCIM
```

The folder `Photos` has to exist. If your Mac asks whether Terminal may use
files on the card, allow it.

Now make a folder `lisbon` inside `Photos`, and drag everything that is in the
card's `DCIM` folder into it. Don't use a photo app's import for this: it may
rename or sort the files, and the check would report that.

Then check the copy against the record:

```sh
fileset check --relaxed --manifest ~/Photos/lisbon.sqlite ~/Photos/lisbon
```

```powershell
fileset check --relaxed --manifest $HOME\Photos\lisbon.sqlite $HOME\Photos\lisbon
```

A good copy ends with `added=0 deleted=0 changed=0`. `--relaxed` compares what
is in the files and leaves out their dates, which can change a little when
they leave the card.

- **`DEL` or `CHG` and a photo's name:** that photo is missing or damaged. Copy
  it from the card again and check again.
- **`ADD` and a name such as `.DS_Store`:** a file your computer added. It does
  no harm.

## 2. Send it home

```sh
irsync -av --progress ~/Photos/lisbon ~/Photos/lisbon.sqlite myserver:photos/
```

```powershell
irsync -av --progress $HOME\Photos\lisbon $HOME\Photos\lisbon.sqlite myserver:photos/
```

This sends the photos and the record. If the wifi drops, leave it running: it
connects again and carries on, for up to a day. If you closed the laptop or
stopped it, run the same command again. It continues where it was.

**If it says `no direct path to myserver`,** this network does not let the two
machines reach each other. Nothing is lost. You can:

- use your phone's hotspot, if your data plan allows it
- run the command again on the next network
- before the next trip, [run your own relay](run-your-own-relay.md), which
  carries the photos when nothing else works

## 3. Check the copy at home

**If you can log in to the server,** for example with ssh, check it there. Use
the path of the folder you shared:

```sh
fileset check --relaxed --manifest /srv/photos/lisbon.sqlite /srv/photos/lisbon
```

If irsync runs there in a container, put `docker exec irsync` in front, and use
the folder's path inside the container, such as `/data/photos`.

Again, `added=0 deleted=0 changed=0` means that the copy is good.

**If you cannot log in,** let irsync compare the two copies from the laptop:

```sh
irsync -acni ~/Photos/lisbon myserver:photos/
```

```powershell
irsync -acni $HOME\Photos\lisbon myserver:photos/
```

It reads every photo on both sides again and changes nothing (`-n`). For each
photo whose copy at home differs, it prints a line like this one:

```text
<fc........ lisbon/IMG_0412.jpg
```

No lines means both copies are the same. If it lists photos, send them again
with the same command without `n`, `irsync -aci`, then compare once more: it
should list nothing then. Here irsync checks its own work, so run `fileset` on
the server as well when you are home.

## 4. Wipe the card

Wipe it only when both checks were good. If one was not, or you could not send
everything yet, keep the card and use another.

Now the photos are in two places: on the laptop and at home. **Keep both.** When
you need the space on the laptop, first make a second copy somewhere else, such
as a disk at a friend's place. irsync copies files; it is not a backup that
keeps old versions. A photo you delete or overwrite by mistake can be gone.

## Good to know

- **Keep the originals as they are.** Edit copies in another folder. If a photo
  app changes the files in `lisbon`, the check reports them as `CHG`.
- **One folder and one record for each shoot** keeps the checks short.
- **Years later,** the same `fileset check` tells you whether a photo has gone
  bad on the disk. See [Check data for bitrot](../fileset/bitrot.md).

## See also

- [Pair a new device with a code](pair-with-a-code.md)
- [Troubleshoot a first sync](troubleshooting.md)
- [Verify an irsync transfer](../fileset/verify-irsync.md)
