## Contributing Guidelines

We welcome community contributions! If you're thinking of contributing, thank you!

We ask that all contributors abide by our [code of conduct](./code_of_conduct.md).


### Opening Issues

We have templates for questions, features, or bug reports, please follow the directions in these templates, but generally:

- Please give as much detail as possible about the feature or issue.
- Include OS, database type, database version, and app version
- Include steps to replicate (eg the SQL to run)

### Pull Requests

It's usually best to open an issue before spending a lot of time working on the code, just in case someone else is working on the same problem. We're always happy to discuss how to implement or design things to help you before you begin work.

Sometimes we don't merge pull requests if they don't meet our design goals, but we really never want this to happen, so please talk to us!

### Style Guide

#### Form Inputs

Use the `.form-group` class when an input has a label, hint, or both. It provides standard flex column layout, label styling, and hint text styling. A standalone input without a label or hint does not need `.form-group`.

```html
<!-- Input only (no .form-group needed) -->
<input type="text" v-model="value">

<!-- With label -->
<div class="form-group">
  <label for="myInput">Label</label>
  <input id="myInput" type="text" v-model="value">
</div>

<!-- With label and hint -->
<div class="form-group">
  <label for="myInput">Label</label>
  <input id="myInput" type="text" v-model="value">
  <div class="hint">Helper text goes here</div>
</div>

<!-- Component input with label and hint -->
<div class="form-group">
  <label>Host</label>
  <masked-input v-model="hostname" />
  <div class="hint">The hostname or IP address of your database</div>
</div>
```

Input components like `MaskedInput`, `FilePicker`, and `ColorPicker` work on their own. Wrap them in `.form-group` only if you need a label or helper text.

#### Privacy mode masking

For inputs that should be masked in privacy mode, use the `MaskedInput` component (`apps/studio/src/components/MaskedInput.vue`).

```html
<div class="form-group">
  <label>Host</label>
  <masked-input v-model="hostname" />
  <!-- OR -->
  <masked-input :value="hostname" @input="hostname = $event" />
</div>
```

### Legal

Selisik is licensed under the GNU General Public License, version 3 or
(at your option) any later version. By opening a pull request you agree that
your contribution is licensed under those same terms. You keep the copyright
to your contribution.

Only contribute code you wrote yourself or that is under a GPLv3-compatible
license. In particular, do not copy code from Beekeeper Studio's
`src-commercial` directory or any other commercially licensed source.
