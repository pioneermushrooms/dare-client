# Browser client

**To host the browser client for your own zone, see [package/README.md](package/README.md)**:
`web/package.sh` builds a tarball with the page, the game, the gateway and server examples.
The page tells the game which zone it plays on with `configure_zone(server, security,
checksum)` before `start_dare_in`; a page that doesn't (the Foundation site's) plays on
Foundation. `build-client.sh` writes the exact client and core commits into `build.json` for
the page to link to.

The package is published as
[subspace-foundation/subspace-browser-client](https://github.com/subspace-foundation/subspace-browser-client):
`web/publish-package.sh <tarball> <checkout>` copies a built package into a checkout of it
(everything but the built game, which goes on the release as the tarball).

## Foundation's own hosting

`web/client/` is the Foundation site's page, which `build-client.sh` stages by default and
`package.sh` replaces with the generic page. Everything that only installs or deploys Foundation's
site is in [foundation/](foundation/README.md), with the history of the prototype; nothing there
goes into the package.
