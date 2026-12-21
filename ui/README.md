# Indicator Agent Chat UI

A responsive Vue 3 chat interface for Indicator Agent. Without a chat service
configured, it runs in demo mode and labels its sample replies as demos.

## Connect a chat backend

The browser can send chat history to a server-side proxy by setting
`VITE_CHAT_API_URL` in a `ui/.env.local` file:

```sh
VITE_CHAT_API_URL=http://localhost:3000/api/chat
```

The endpoint should accept a `POST` request with a `messages` array containing
`role` and `content` fields. It can return either `{ "reply": "..." }` or an
OpenAI-compatible `{ "choices": [{ "message": { "content": "..." } }] }`
response. Restart Vite after changing the environment file.

Keep provider credentials on the server. Vite exposes `VITE_*` variables to
the browser, so do not put API keys in the UI environment.

## Recommended IDE Setup

[VS Code](https://code.visualstudio.com/) + [Vue (Official)](https://marketplace.visualstudio.com/items?itemName=Vue.volar) (and disable Vetur).

## Recommended Browser Setup

- Chromium-based browsers (Chrome, Edge, Brave, etc.):
  - [Vue.js devtools](https://chromewebstore.google.com/detail/vuejs-devtools/nhdogjmejiglipccpnnnanhbledajbpd)
  - [Turn on Custom Object Formatter in Chrome DevTools](http://bit.ly/object-formatters)
- Firefox:
  - [Vue.js devtools](https://addons.mozilla.org/en-US/firefox/addon/vue-js-devtools/)
  - [Turn on Custom Object Formatter in Firefox DevTools](https://fxdx.dev/firefox-devtools-custom-object-formatters/)

## Type Support for `.vue` Imports in TS

TypeScript cannot handle type information for `.vue` imports by default, so we replace the `tsc` CLI with `vue-tsc` for type checking. In editors, we need [Volar](https://marketplace.visualstudio.com/items?itemName=Vue.volar) to make the TypeScript language service aware of `.vue` types.

## Customize configuration

See [Vite Configuration Reference](https://vite.dev/config/).

## Project Setup

```sh
npm install
```

### Compile and Hot-Reload for Development

```sh
npm run dev
```

### Type-Check, Compile and Minify for Production

```sh
npm run build
```
