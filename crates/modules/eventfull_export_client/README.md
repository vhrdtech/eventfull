# eventfull_export_client

The app's side of an export module that is a program of its own. `ExportProgram::start` starts a module the person allowed
(`eventfull_module_host`). The program then is an `ExportModule` like one built into the app, so `eventfull_export_host`
exports through it without knowing the difference. Each call has the limit of the contract; a program that does not answer
in time is ended.
