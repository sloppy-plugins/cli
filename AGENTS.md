# Standalone CLI repository

This repository owns Sloppy CLI, the Plugins Management companion, their shared
portable contracts and security code, installer engine, signing automation and
documentation. It must build and test independently. The Sloppy receiver,
built-in actions, avatar and application source stay private and are not inputs
to this repository or any GitHub workflow. Do not add a private-source checkout,
private build producer, repository access token or dependency on the desktop app.
The companion connects only through Sloppy's documented authenticated service API.

Shared bootstrap helpers are vendored from a pinned public SDK commit; update
with scripts/vendor-sdk.py and preserve their license and provenance.

Work on main synchronized with origin/main. Commit and push validated changes to
origin, then update the consuming repository gitlink. GitHub is a manual mirror:
never stage, commit or push to it as part of synchronization. Releases are built
from manually committed GitHub mirror tags. Credentials belong in the protected
release environment or local Keychain, never in source or build artifacts.
