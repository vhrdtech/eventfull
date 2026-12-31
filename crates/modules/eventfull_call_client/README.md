# eventfull_call_client

The app's side of the link to a module that is called from a menu: `CallProgram`.

It starts what the person allowed (`eventfull_module_host`) and makes one long call at a time, which goes on as long as the module
reports. It checks neither the click nor the person's yes, and it does not clean an answer: an app takes `eventfull_call_host`,
which does all three.
