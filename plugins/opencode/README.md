# Byheart for OpenCode

There are three ways to the same thing. Restart OpenCode after any of them.

- **You have the program**, from Homebrew, npm or Cargo: run `byheart init`. It sets up OpenCode and your other agents.
- **You have nothing yet:** run `opencode plugin add byheart-cli`. The npm package is the plugin, and it gets the program by itself.
- **You want it in one project:** copy [`byheart.js`](byheart.js) to `.opencode/plugins` there. It runs the `byheart` that is on your path.
