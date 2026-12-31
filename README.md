# Muze Playlist Maker

Turn a folder of copied songs into a tiny `.m3u8` playlist that points to the
real files in your music library — **no duplicate songs, ever**.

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
(duplicating every file, on your PC *and* your phone), this app fixes that.
It reads the song names in your old playlist folder, finds the real files in
your genre folders, and creates a small `.m3u8` playlist like:

```text
#EXTM3U
#EXTINF:-1,Korn - Coming Undone
Metal/Korn - Coming Undone.mp3
```

The playlist file is only a few hundred bytes. The songs stay exactly where
they are — the app never copies, moves, or deletes any music.

![Muze Playlist Maker matching a playlist folder against a music library](docs/screenshot.svg)

## Download

Grab `Muze-Playlist-Maker.exe` from the
[Releases](https://github.com/30ship/muze-playlist-maker/releases) page.
It's a single file — no installer. Just double-click it.

> **Windows SmartScreen note:** the `.exe` is not code-signed (signing
> certificates cost money), so Windows may show an "unknown publisher"
> warning the first time you run it. Click **More info → Run anyway** if you
> trust the download. The full source code is right here in this repo, and
> you can also build it yourself (see below).

## How to use

1. **Choose your source folder** — your real music library, for example
   `D:\Muze` (the folder that contains `Metal`, `Rock`, `Rap`, …).
2. **Choose your playlist folder** — the folder of copied songs you want to
   turn into a playlist. It can be inside `D:\Muze` or anywhere else.
3. The app matches every song by file name and shows you the result:
   - **Matched** — found in exactly one genre folder.
   - **Choose genre** — the song exists in more than one genre folder;
     pick the right one from the dropdown.
   - **Only copy** — the song exists only inside the playlist folder itself,
     so the playlist would point at the copy. Keep that folder if you use it.
   - **Not found** — the song isn't in your source folder; it's flagged and
     left out of the playlist.
4. Reorder songs with the ↑ ↓ buttons or remove them with ×, and give the
   playlist a name (it defaults to the playlist folder's name).
5. Click **Create .m3u8 in source folder**. The playlist is saved at the top
   of your source folder, for example `D:\Muze\Night Drive.m3u8`.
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

## Using the playlist on Android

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
git clone https://github.com/30ship/muze-playlist-maker.git
cd muze-playlist-maker
cargo build --release
```

The executable will be at `target/release/muze-playlist-maker.exe` on
Windows. Run the tests with:

```sh
cargo test
```

The matching/scanning logic lives in `src/lib.rs` with unit tests; the
[egui](https://github.com/emilk/egui) GUI is in `src/main.rs`.

## Forking and contributing

Forks and pull requests are very welcome — that's what this repo is for.
Ideas that would be great additions: picking songs directly from the source
folders, fuzzy matching for renamed files, and translations.

## License

[MIT](LICENSE) — do whatever you like with it, just keep the copyright
notice.
