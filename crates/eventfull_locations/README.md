# eventfull_locations

Storage locations of an app's projects over several drives, much as a game launcher keeps library folders on each disk.

A location is a folder whose root holds the app's marker file. The marker is a small TOML file with the location's id and name. The base is the app's own folder, such as `~/Scopewright`. Every other location is registered once, by adding an empty folder: the crate writes the marker into it. From then on the folder is a location on every PC. It shows as online while its drive is plugged in and as offline while it is not, and no PC has to adopt it.

```rust
use eventfull_locations::{App, Fallback, Locations, Membership, ScanRoot, Watch, WatchSettings, init_base};

const APP: App = App {
    marker: ".scopewright-library.toml",
    head: "A location of Scopewright's projects.",
    membership: Membership::AnyMarker,
    move_file: ".scopewright-move.toml",
    move_head: "A move of this project between locations of Scopewright has not ended.",
};

let base = init_base(&APP, &home.join("Scopewright"), "Home", now)?;
let locations = Locations::new(APP, base, settings.seen_locations)?;
let ssd = locations.add(Path::new("/run/media/me/ssd/Scopewright"), "Big SSD", now)?;
locations.set_new_projects(Some(ssd.id))?;

// While the SSD is unplugged, new projects go to the base, and `instead` says why.
let target = locations.new_projects(Fallback::Base)?;

// A thread finds drives as they are plugged in and pulled.
let watch = Watch::start(locations.clone(), WatchSettings::default(), |refresh| {
    if refresh.seen_changed {
        // Save locations.seen() in the machine settings.
    }
})?;
```

## Online and offline

Every use checks the marker again. A location is online only while its folder holds its own marker, so the crate never writes into an empty mount point of an unplugged drive. `Offline` says why a location is offline:

| `Offline` | The location's folder |
|---|---|
| `NoMarker` | Holds no marker, or is gone: the drive is unplugged. |
| `OtherMarker` | Holds the marker of another location: another drive is mounted there. |
| `OtherLibrary` | Holds a marker of another library (`Membership::BaseLibrary`). |
| `Unreadable` | Holds a marker that does not read. |
| `Gate` | Is held offline by the app (`LocationGate`), for example until it deletes what was removed while the drive was away. |

`Locations::states` gives each location with its state and its free space. `Locations::new_projects` gives the location that new projects go to. It refuses a location that is offline or has less free space than `Locations::free_min`, or it falls back to the base when asked to.

## What a PC remembers

A PC keeps the locations it has seen (`Locations::seen`) in its machine settings, only to show them while they are offline. Three operations change that list:

| Operation | Takes | Effect |
|---|---|---|
| `add` | An empty folder, or one with a marker | Writes a new marker into an empty folder; takes a folder with a marker under the name in its marker. |
| `forget` | An offline location | Drops it from this PC. Its drive keeps its marker, so it shows again when it is plugged in. |
| `remove` | An online location with no files | Deletes its marker, so that it is a location on no PC. |

## Finding drives

`Locations::refresh` scans the mount points for markers, at each mount's root and one folder below it. `ScanRoot::system` lists the mount points: `/run/media/<user>`, `/media/<user>`, `/media`, and `/mnt` on Linux, `/Volumes` on macOS, and the drive letters on Windows. A marker that this PC has not seen is a new location. A known location found at another path, while its old path is offline, moves to the new path. A `Watch` runs the refresh on a thread at the interval in `WatchSettings::poll` and passes on each refresh that found a change.

## Finding a project by its id

`LocationsFinder` implements the store's `Finder` over the online locations. A project that references another project by its id still opens after the referenced project file was moved to another location by hand. The search reads only the head of each `*.wwt` file and is bounded by depth and by file count (`FinderOptions`).

## Moving a project to another location

`Locations::plan_move` plans the move of a project to another location and locks its project file, so no writer opens it while it moves. `ProjectMove::run` then moves it and reports each step to a `MoveWatch`. `MoveProgress` is a watch that another thread, such as a window, reads and cancels. A project has one of two shapes (`ProjectShape`): a folder that holds the project file and everything else, as Zyablik keeps a broadcast, or a project file `<name>.wwt` with its folder of files `<name>.files` beside it.

```rust
let planned = locations.plan_move(&project, ssd.id)?;
let progress = MoveProgress::new();
let moved = planned.run(&locations, &mut progress.clone(), &NoRecords)?;
```

On one file system, the move renames the project into place. Across file systems, it copies each file into the target's `.partial/` folder and hashes it with SHA-256 on the way. It then reads each copy back past the page cache and compares the hashes, checks that the copy holds the same files, and opens the copy's project file to check its `ProjectId`. A copy that differs is refused, and the source stays as it was.

The move takes these steps (`MoveStep`):

1. Held: the project file is locked.
2. Copied: every file is copied and synced, or, on one file system, a move file is written into the project.
3. Verified: every copy reads back with its source's hash and opens as the same project.
4. Placed: the copy, with a move file in it, is renamed to its place.
5. Switched: the app's record names the copy (`MoveRecords::switch`).
6. Removed: the source is renamed into its location's `.partial/` folder and removed there.
7. Done: the move file is removed.

A cancel stops the move before step 4 and leaves no copy. From step 4 on, the move runs to its end.

### Recovering after a crash

A crash at any step leaves the source or the copy whole. Before step 4, only debris in a `.partial/` folder remains. From step 4 on, the copy holds the move file (`MoveRecord`), which names the location the project came from and the size, time, and hash of each file. `Locations::recover_moves` runs when the app starts. It clears the debris and ends each move whose move file it finds, as the app's records say (`MoveRecords::recorded`):

| The record names | The source | Outcome (`Recovered`) |
|---|---|---|
| The source | Unchanged, or gone | The record switches to the copy, the source is removed: `Ended` |
| The source | Written after the copy | The copy is removed: `TakenBack` |
| The copy | Unchanged, or gone | The source is removed: `Ended` |
| The copy | Written after the copy | Both stay: `Kept` |
| Either | On an offline location | The record switches to the copy, and the source goes at a later recovery: `Switched` |

An app that keeps no records of where its projects are, such as Scopewright, passes `NoRecords` and finds each project by its id. The move file is the one that Zyablik 0.9.2 writes, so a move that Zyablik left unfinished ends the same way.

## One marker file per app

Each app names its own marker file, its move file, and their first comment lines (`App`), so one drive can hold locations of several apps. `Membership` decides which markers count:

| `Membership` | A marker is a location when | Used by |
|---|---|---|
| `AnyMarker` | It is the app's marker | Scopewright (`.scopewright-library.toml`) |
| `BaseLibrary` | It names the base's library, which keeps two libraries on one drive apart | Zyablik (`.zyablik-library.toml`) |

The format is the one that Zyablik 0.9.2 writes, and a marker it wrote reads unchanged:

```toml
# A location of a Zyablik library. Zyablik writes into this folder only while this file is in it.
id = "bbcb4a760c1ab3052958f336ffbd0fc6"
library = "5ce591fc985b09fec76ea759b863c2c6"
name = "ext1"
created_s = 1764633600
```
