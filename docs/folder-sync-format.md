# The files of a sync folder

The phone app keeps playlists, favourites and listening history the same on several devices through a folder that some
other program (Syncthing, a cable) carries between them. This page describes the files, so that another program can read
them. The code is in `composeApp/src/commonMain/kotlin/io/github/nikitasud/latentjam/app/sync/`: `SyncFormat.kt` for the
lines, `SyncMerge.kt` for the rules. The files are not encrypted.

## Who writes what

| Name | Content |
| --- | --- |
| `latentjam-<device>.ljsync` | Favourites and playlists as that device knows them, with everything it has taken over |
| `latentjam-<device>-<yyyy-MM>.ljhist` | The listens in that device's log that started in that month (UTC) |

`<device>` is 16 lowercase hexadecimal digits, drawn at random. **A device writes only files with its own id** and reads
all others. Any other name in the folder is to be ignored, including a carrier's temporary files and conflict copies.

Each file is a whole state, not a list of changes. It can be read late, twice or in any order. A program that only reads
needs no id of its own and must not write, rename or delete anything here.

## Lines

UTF-8, each line ended by a line feed. Fields are separated by a tab. Inside a field `\\`, `\t`, `\n` and `\r` stand for a
backslash, tab, line feed and carriage return; any other escape is damage. Times are milliseconds since 1970, UTC. Yes and
no are `1` and `0`. An empty field means "not known". Ignore a record whose first field you do not know, and extra fields at
the end of a line.

The first line:

`LATENTJAM-SYNC` · format version (`1`) · `state` or `history` · device id · device model · counter · written at · content hash

A file with a larger version must be left alone. The counter grows with every file the device writes. The content hash is
64-bit FNV-1a over the lines between the first and the last, each with its line feed; an unchanged hash means unchanged
content.

The last line: `Z` · number of lines before it · CRC-32 of those lines with their line feeds, 8 hexadecimal digits.

**Use nothing from a file before its last line has been read and fits.** Files are written in place on Android, so one that
is cut short is ordinary; it is written again.

## Songs

`S` · reference · title · artist · album · length in ms

Devices have no common id for a song. The reference (`r0`, `r1`, …) is valid in this file only. Match a song by its names:
title and artist equal, album equal or unknown on one side, length within 2 seconds; without an artist, only the exact
length. Names are compared in normal form, without case or extra spaces (`songName` in `SyncSongs.kt`).

## `state` files

Every value carries the moment it was decided, its stamp. A stamp need not be a real
moment: a device that keeps no history, or that joins with an old library, only says what came after what. Of
two stamps for one thing the later wins. Where several `S` lines of one file are one song to the reader (a device with two
copies), "yes" in any of them is that file's word on the song, whatever the stamps; the special cases of
equal stamps are in `SyncState.kt`. Things that were removed stay in the file as removed: that is how an old device learns
of it.

- `H` · song · is a favourite · stamp
- `A` · playlist id · smaller playlist id: the first playlist was joined with the second and goes by that id now. Follow
  these until an id has no such line. The rows of the first keep their stamps and get `z` before their place. The app
  joins two living playlists of one name when neither device knew the other's yet; a reader needs only these lines.
- `P` · playlist id · created at · name · stamp · used by SMART · stamp · deleted · stamp
- `E` · playlist id · song · occurrence · is in the playlist · stamp · place · stamp of the place

A row (`E`) is told by its playlist, song and occurrence, from 1, for a song that is there more than once. The rows that are
in the playlist, sorted by place as plain text, are the playlist's order. Rows with one place are ordered by the song's
names. A playlist that is deleted but still has a row in it is alive: the device that deleted it had not seen that row.

## `history` files

`L` · song · started at · played ms · track length ms · finished · skipped · play mode · heard ms · has origin · start ·
place in the SMART plan · parent · picked from · personal change · left at ms

The fields are those of `ListenEvent` and `ListenOrigin` in `core/history`. A device's files also hold the listens it took
over from others, so one listen is in several files. Two lines are one listen when start, played, heard, length, finished
and skipped are equal. Listens imported from ListenBrainz or Last.fm are one when start, title and artist are equal
(`listenKey` in `SyncListens.kt`; how an imported listen is told is `isImported` in `core/history`, `HistoryTypes.kt`).

One listen can also be in two forms: heard in the app on one device and imported from a scrobbler's history on another. The
app keeps one of them (`ListenTwins` in `SyncListens.kt`): of an imported listen and one heard in the app that start within
two minutes the latter; of two imported ones that start within two minutes, or within less than the song's length where it
is shorter, the one that is not on a whole minute, then the earlier. Listens that stand together in one device's file are all
kept.

A history that was cleared, or is no longer saved, has no files. That does not ask other devices to forget anything.

## Known limits

Songs are told by their names, so devices whose tags differ see different songs:

- Two copies with different names that were merged on one device stay two songs on the others, in favourites and playlists
  too, until they are merged there. A playlist deleted elsewhere before that device heard of the merge can come back with the
  merged songs in it.
- After a title, artist or album was changed on one device only, taking that song out of the favourites or a playlist there
  does not reach the others.
- A playlist deleted here while another device gave one of its songs a new name stays on that device with that song. Here
  it is not shown, for it would stand empty, until it is deleted there or the song arrives.
- Devices that exchange files after a name was corrected on one of them and before it is on the other can go on counting a
  favourite or playlist song of the old name as not on the device. Nothing is lost by it.
