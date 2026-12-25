# LatentJam privacy policy

Effective 25 December 2026. Applies to the LatentJam app for Android and iOS, whether
installed from Google Play, the App Store, or a build downloaded from this repository.

## The short version

LatentJam collects no personal data. It has no account, no analytics, no advertising, no
crash reporting and no server. The Android app does not even request the internet permission,
so it cannot send anything anywhere. Everything the app knows lives on your device and
leaves it only if you copy it out yourself or turn on sync through a folder. Like every music player, though, it hands the
track that is playing (and, on Android, the queue) to the system's media controls, where the
operating system and apps allowed to control media or read notifications, such as a voice
assistant, can read them on their own terms.

## What the app reads on your device

- **Your music files and their tags** — title, artist, album, genre, year, language, lyrics
  and cover art embedded in the files — to build the library, the audio index, the
  recommendations, the map, search and the duplicate finder. The audio is analysed on the
  device with bundled models; no audio or metadata is uploaded.
- **Listening history** — which tracks you played, skipped or finished, and when; how each one
  started (you picked it, the previous track ended, you skipped or repeated, or the
  recommendations queued it, with its place in that queue); the playlist, album, artist,
  genre or folder playback started from; where you picked a track (search, the queue, a
  collection, For You or outside the app); which songs the recommendations lined up and whether
  you played them; and when you hearted a song — used for statistics, "For You" and the
  recommendations. It is recorded only while *Save listening history* is on in Settings, where
  it can also be cleared at any time.
- **Your playlists, favourites, hidden tracks, duplicate decisions and settings.**
- **Your audio outputs** — the kind (speaker, wired, USB, Bluetooth or other) and, when it has one,
  the name of the output in use and, on Android, of the other connected outputs, such as the name
  of a Bluetooth headset or a USB DAC — to apply the output level saved for each. A name is stored
  only for an output that has such a level (one you set, one the app gave it so that it would not
  start louder than your other outputs, or one that came with a restored backup) and, on Android,
  for an output on which 32-bit float audio failed to start, so that the app can use 16-bit audio
  there instead. That note is removed when float audio plays on the output again, and when the
  app is updated. Device names often contain a person's name.

All of this is stored in the app's private storage on the device. The app shares nothing
with the developer or with any third party.

## Permissions and why they are asked for

| Permission | Why |
| --- | --- |
| Read audio files (Android), Media Library (iOS) | To find and play your music |
| Write audio files (Android 9 and older) | To save edited tags or delete a file when you ask; older Android has no per-file consent |
| Notifications | Playback controls in the notification shade |
| Foreground service | To keep playing with the screen off and to index files in the background |
| Modify audio settings | Equaliser and volume normalisation |
| Keep the device awake | Uninterrupted playback |
| Display over other apps (Android, optional) | Asked for only if you turn on Player on the lock screen: lets that player open over the lock screen when the screen turns off while another app is in front. The app draws no overlays |

## Things that happen only when you ask

- **Tag editing** rewrites the tags inside your own audio files, on the device.
- **Delete file** removes a file through the system's own confirmation dialog.
- **Opening a file from another app** (Android): an audio file you open in LatentJam from a file
  manager or another app plays even when it is not in your library. To go on playing it the app
  keeps its own copy of the file in its cache. It removes that copy within a couple of minutes
  after the track has left the queue, or when another such file starts playing; a copy left
  behind because the app was closed first is removed when the app is opened again later, and
  Android may clear the cache sooner. Playing such a file is left out of the listening history,
  the statistics and the recommendations. *Add to library* in the track's menu saves a copy of
  the file to `Music/LatentJam` on Android 10 and newer, and on older versions to the app's own
  media folder (`Android/media/…/LatentJam`), which Android removes together with the app.
- **Local backup** writes a backup file to the location you choose, and restores from it. The file
  carries your playlists, favourites, listening history, recent searches, hidden tracks, SMART
  exclusions, the duplicate finder's decisions and settings. The settings include your output
  levels, each saved with the name of its output (for example the name of a Bluetooth headset or a
  USB DAC), and the equaliser presets you saved, with the names you gave them.
- **Sync through a folder** is off until you choose a folder. The app then writes files there with your
  playlists, favourites and listening history: names of playlists (also deleted ones), titles, artists
  and albums of songs, when each playlist was made, when each song was hearted or put into a playlist, everything the listening history
  above holds (also the name or folder path of what playback started from), and the model of the
  device. While *Save listening history* is off, no listens are
  written, and for new hearts and playlist songs only the order of your decisions, not their time; times written before,
  or received from your other devices, stay in the files. Clearing the history
  removes the listens from this device's files, not the times of hearts and playlist songs. The files are not
  encrypted: every app, person and device that can open the folder can read them. The app also reads
  the files your other devices put there and adds their listens to this device's history, statistics
  and recommendations, and passes on what it received. It sends nothing itself; what carries the folder to other devices is the
  program you set up for that. Turning sync off can delete this device's files from the folder, but
  not what other devices received and keep in their own files, nor older versions that program keeps.
- **Listening history import** reads a file you choose (a ListenBrainz export or a Last.fm CSV),
  on the device, and adds the listens that match your library to the listening history.

## Third parties

There are none. The app embeds no analytics, advertising or tracking SDKs. The store you
installed from (Google Play or the App Store) may collect install and crash statistics on its
own terms, described in that store's privacy policy; LatentJam itself sends nothing.

## Deleting your data

Uninstalling the app removes everything it stored, except backup files and the files in a sync
folder: turn sync off first to delete this device's. Inside the app, Settings offers separate
controls to clear the listening history and the audio analysis.

## Children

LatentJam is a general-purpose music player and is not directed at children.

## Changes

Changes to this policy are published in this file with a new effective date.

## Contact

Questions go to the project's issue tracker:
<https://github.com/Nikita-sud/latentjam/issues>.
