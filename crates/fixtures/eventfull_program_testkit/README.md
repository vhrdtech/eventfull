# eventfull_program_testkit

What a module that is a program is tested with, whatever its contract. Development dependency only.

- `check_program`: its shape file, its shape when it runs, a check of its contract over standard input and output, its end.
- `Bench`: a program installed, allowed and started as an app starts it, with the confinement of the system.
- `relay`: the `main` of a test's relay, the app's own program that confines itself and becomes the module.
