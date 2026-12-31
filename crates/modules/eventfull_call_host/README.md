# eventfull_call_host

The app's side of a menu entry that calls its module (`eventfull_call_api`). The module is a program of a stranger, so each step
gives a type that only the step before can give.

- `fits`: whether an entry stands in the menu of what was clicked.
- `selection`: what is selected in a lane, brought to the project's reference clock.
- `Ready::of`: the call of an entry, checked. It exists only for an entry of the module's own shape file, with a click that fits.
- `Ready::asks`: whether the person must agree. `Ready::agreed` takes the `PersonsYes`, `Ready::unasked` goes on without one where
  the module states a mild effect. An app may always ask.
- `Caller::call`: starts the module, sends the call once, and ends the module. One call of a module runs at a time.
- `CallFailed`: why there is no answer, and by `is_untouched` whether nothing was done for certain.

The effect that a module states permits nothing. It is the module's own word, so it can only make the app ask more. What holds a
module back is its confinement and what the person granted (`eventfull_module_host`).

A call is never sent again. When the module crashes, hangs or breaks its link, nobody knows how far the call got, and the error
says so.

What the app adds: the dialog. It shows the module's id (`Ready::module`) beside the label, as a label may look like that of another
module, and it makes the `PersonsYes` in that one place.

In a browser no program starts, so `Caller` and `CallFailed` are not there.
