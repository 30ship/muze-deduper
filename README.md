# Muze Deduper

Find exact duplicate media files and replace the copies with hard links,
soft links, or tiny `.m3u8` playlists — **no duplicate songs, videos, or
images, ever**. It also includes the original Playlist Maker mode.

Muze Deduper started life as Muze Playlist Maker, built to stop copy-pasting
songs into playlist folders. It grew up: now it can scan a whole library,
prove which files are exact duplicates, and reclaim the wasted space
safely.

![Muze Deduper playlist maker mode matching a playlist folder against a music library](docs/screenshot.svg)

## Download

Grab `Muze-Deduper.exe` from the
[Releases](https://github.com/30ship/muze-deduper/releases) page.
It's a single file — no installer. Just double-click it.

> **Windows SmartScreen note:** the `.exe` is not code-signed (signing
> certificates cost money), so Windows may show an "unknown publisher"
> warning the first time you run it. Click **More info → Run anyway** if you
> trust the download. The full source code is right here in this repo, and
> you can also build it yourself (see below).

The app starts fresh every launch — empty fields, nothing remembered,
nothing scanned automatically.

## Find duplicates

1. Choose a folder, for example `D:\Muze`, and click **Scan for
   duplicates**.
2. The scan covers **audio, video, and images** (mp3, flac, mp4, mkv, jpg,
   png, heic, …) in every subfolder. Symlinked folders and files are
   skipped, as is the `.muze-icons` folder.
3. Duplicates are proven by exact content in three passes — same size,
   then same sample hash, then same full
   [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) hash — so two different
   files that merely share a name are never touched, and most files are
   never fully read. The scan runs in the background with progress shown.
4. You get a report first; **nothing is changed yet**. Groups are sorted by
   wasted space, the **oldest copy is pre-selected as the original** (click
   a different radio button in any group to change it), every other copy
   has a checkbox, and there are **Select all / Select none** buttons.
   Copies that are already hard links to the original are marked
   "already linked" and cannot be selected. You can also set an
   **action for all groups** at once, and if you filled in the optional
   **source folder**, the **Use source folder as original** button keeps
   the copy inside that folder as the original and selects every copy
   outside it — groups with no source copy are left unselected, and
   nothing inside the source folder is ever changed.
5. Pick an action per group:
   - **Hard link** (suggested on the same drive) — the copy is replaced by
     a link that looks and acts exactly like the real file and takes zero
     extra space. Works in every player.
   - **Soft link** (suggested across drives) — a pointer to the original.
     On Windows this may need Developer Mode or admin rights, and it
     breaks if you move the original.
   - **Playlist (.m3u8)** — for audio/video: the original is added to a
     playlist file in the copy's folder (named after that folder, entries
     are relative paths, never duplicated), then the copy is recycled.
     Not applicable to images.
   - **Delete copy only** — the copy goes to the Recycle Bin, nothing is
     left in its place.
6. Click **Apply**, then confirm with the red **Yes, apply now** button.

### Safety

- The chosen original is **never touched**.
- A log, `muze-deduper-log.txt`, is written in the scanned folder
  **before** anything changes, listing every planned action, then each
  result.
- Link actions rename the copy to a temporary backup first, create the
  link, and only then recycle the backup. If link creation fails, the
  backup is renamed back and that file is reported as failed; the rest
  continue.
- Removed copies go to the **Recycle Bin**, not permanent deletion — so
  everything can be undone until you empty it. (That also means the space
  is only truly freed once the Recycle Bin is emptied.)

## Playlist Maker

Turn a folder of copied songs into a tiny `.m3u8` playlist that points to
the real files in your music library.

If your music library looks like this:

```text
D:\Muze\
  Metal\
  Night\
  Radio\
  Rap\
  Rock\
  Shrek\
  Solo\
  Trap\
```

…and you used to make playlists by copy-pasting songs into a new folder
(duplicating every file, on your PC *and* your phone), this mode fixes
that. It reads the song names in your old playlist folder, finds the real
files in your genre folders, and creates a small `.m3u8` playlist like:

```text
#EXTM3U
#EXTINF:-1,Korn - Coming Undone
Metal/Korn - Coming Undone.mp3
```

1. **Choose your source folder** — your real music library, for example
   `D:\Muze` (the folder that contains `Metal`, `Rock`, `Rap`, …).
2. **Choose your playlist folder** — the folder of copied songs you want to
   turn into a playlist. It can be inside `D:\Muze` or anywhere else.
3. The app matches every song by file name and shows you the result:
   **Matched**, **Choose genre** (exists in more than one genre folder —
   pick from the dropdown), **Only copy** (exists only inside the playlist
   folder), or **Not found** (flagged and left out).
4. Reorder songs with the ↑ ↓ buttons or remove them with ×, and give the
   playlist a name (it defaults to the playlist folder's name). The exact
   file is shown in the black, scrollable playlist preview.
5. Click **Create .m3u8 in source folder**. If that playlist already
   exists, a big red **Replace existing .m3u8** button appears under the
   warning.
6. Double-click the playlist to test it. Once it plays correctly, you can
   delete the old duplicate playlist folder and get your disk space back.

### A custom icon for each playlist (Windows)

An `.m3u8` file can't carry its own icon, but a Windows shortcut can. So
when you create a playlist, the app also creates a shortcut beside it —
for example `Night Drive.lnk` next to `Night Drive.m3u8` — with its own
icon. Click the shortcut to play.

- Pick your own **PNG, JPG, or `.ico`** in the "Icon image" box and the app
  converts it into that playlist's icon.
- Leave it empty and an icon is **auto-generated from the playlist name**
  (a vinyl record whose colors differ per name).
- The `.ico` files live in a `.muze-icons` folder beside your playlists;
  keep that folder or the shortcuts lose their pictures (they still work).
- Untick "Shortcut with custom icon" if you don't want shortcuts at all.

This is PC decoration only: the `.m3u8` itself is unchanged, so it still
works on your phone exactly as before.

### Using the playlist on Android

The same `.m3u8` file works on your phone, because its entries are relative
paths like `Metal/Korn - Coming Undone.mp3`:

1. Copy your music library to your phone keeping the same folder structure
   (for example `Internal storage/Muze/Metal/…`).
2. Copy the `.m3u8` file into the top of that folder
   (`Internal storage/Muze/`).
3. Open it with a player that supports `.m3u8` playlists, such as Poweramp,
   VLC, or foobar2000.

Each song then exists once on your PC and once on your phone — never twice
on either. When you make a new playlist, you only copy the tiny `.m3u8`
file, not the songs.

## Build from source

You need [Rust](https://rustup.rs/) (stable). Then:

```sh
git clone https://github.com/30ship/muze-deduper.git
cd muze-deduper
cargo build --release
```

The executable will be at `target/release/muze-deduper.exe` on Windows.
Run the tests with:

```sh
cargo test
```

The duplicate-finding, matching, and icon logic lives in `src/lib.rs` with
unit tests; the [egui](https://github.com/emilk/egui) GUI is in
`src/main.rs`.

## Forking and contributing

Forks and pull requests are very welcome — that's what this repo is for.
Ideas that would be great additions: picking songs directly from the source
folders, fuzzy matching for renamed files, and translations.

## License

[MIT](LICENSE) — do whatever you like with it, just keep the copyright
notice.
