# Console services

- Trace a console import from the exported module table through its ABI shim
  and host implementation. Keep guest layouts, memory ownership, handle
  lifetimes, callbacks, and synchronization compatible with existing callers.
- Exercise failures as well as successful calls. Prefer small synthetic inputs
  and Windows workspace tests over driving an application through menus.
- Keep build-specific adapters distinct from general service behavior. A title
  workaround should have a build check and stay inactive for unknown builds.
- Input changes should preserve physical pad and keyboard fallback behavior.
  Compare actual focus, reconnect, and menu behavior when the change relies on
  those conditions.
