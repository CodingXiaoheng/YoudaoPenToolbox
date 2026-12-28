# Web Frontend Assets

- `src/`: Pure static **WebUSB + WASM** web edition built by `scripts/build_web.py` into `dist/web/`.
  Also hosts shared `styles.css` and `favicon.svg` reused by the desktop embedded WebUI.
- `webui/`: Local loopback HTTP **WebUI** (`index.html`, `app.js`) embedded directly into the `pen-toolbox` desktop binary (`host/rk-rescue-cli/src/webui/`).
- `scripts/`: `build_web.py` (static bundle builder) and `deploy.sh` (requires `PEN_WEB_DEPLOY_REMOTE` or positional `user@host`).
- `tests/`: Node.js unit & syntax verification suite (`web_stack.test.mjs`).
