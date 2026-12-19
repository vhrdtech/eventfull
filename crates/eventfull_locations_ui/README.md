# eventfull_locations_ui

The storage locations widget: an app's drives and the projects on each, over `eventfull_locations`.

- A rail of locations: online, or offline with why; free space as a bar with its number. Each card also gives its projects' count and size and where new projects go.
- The picked location's projects with their size and age, each with a Move menu. A target that cannot take the project is off with why: offline, no room, the same location.
- A running move shows its step and bytes and a cancel that asks first; a cancel after the copy is placed is off with why.
- Add, Remove and Forget a location, Send new projects there; Remove and Forget ask first.

The app fills a `LocationsModel` each frame from `Locations::states`, its projects and the snapshot of each running move. `LocationsView` returns an `Intent` and never acts: the app turns it into its own command, the same one an agent reaches.
