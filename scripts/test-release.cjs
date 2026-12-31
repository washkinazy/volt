// Run with the release-please version bundled by the pinned GitHub Action.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {execFileSync} = require('node:child_process');
const Ajv = require('ajv');
const toml = require('@iarna/toml');
const {Version} = require('release-please/build/src/version');
const {GenericToml} = require('release-please/build/src/updaters/generic-toml');
const {Generic} = require('release-please/build/src/updaters/generic');
const {DefaultVersioningStrategy} = require('release-please/build/src/versioning-strategies/default');

const root = path.resolve(__dirname, '..');
const config = JSON.parse(fs.readFileSync(path.join(root, 'release-please-config.json')));
const validate = new Ajv({strict: false, formats: {'uri-reference': true}})
  .compile(require('release-please/schemas/config.json'));
assert(validate(config), JSON.stringify(validate.errors));
const settings = config.packages['.'];
const strategy = new DefaultVersioningStrategy({
  bumpMinorPreMajor: settings['bump-minor-pre-major'],
  bumpPatchForMinorPreMajor: settings['bump-patch-for-minor-pre-major'],
});
for (const [type, breaking, expected] of [['fix', false, '0.1.1'], ['feat', false, '0.2.0'], ['feat', true, '0.2.0']]) {
  const next = strategy.bump(Version.parse('0.1.0'), [{type, breaking, notes: []}]);
  assert.equal(next.toString(), expected);
}
const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'release-test-'));
try {
  const manifest = '.release-please-manifest.json';
  const [major, minor, patch] = fs.readFileSync(path.join(root, 'VERSION'), 'utf8')
    .trim().split('.').map(Number);
  const version = Version.parse(`${major}.${minor}.${patch + 1}`);
  fs.mkdirSync(path.join(temp, 'scripts'));
  fs.copyFileSync(path.join(root, 'scripts/check-version.py'), path.join(temp, 'scripts/check-version.py'));
  fs.writeFileSync(path.join(temp, settings['version-file']), `${version}\n`);
  fs.writeFileSync(path.join(temp, manifest), JSON.stringify({'.': version.toString()}));
  for (const extra of settings['extra-files']) {
    assert(['toml', 'generic'].includes(extra.type));
    const updater = extra.type === 'toml'
      ? new GenericToml(extra.jsonpath, version)
      : new Generic({version});
    const original = fs.readFileSync(path.join(root, extra.path), 'utf8');
    const destination = path.join(temp, extra.path);
    fs.mkdirSync(path.dirname(destination), {recursive: true});
    fs.writeFileSync(destination, updater.updateContent(original));
  }
  const oldLock = toml.parse(fs.readFileSync(path.join(root, 'Cargo.lock'), 'utf8'));
  const newLock = toml.parse(fs.readFileSync(path.join(temp, 'Cargo.lock'), 'utf8'));
  assert.deepEqual(newLock.package.filter(p => p.source), oldLock.package.filter(p => p.source));
  const check = (...args) => execFileSync('python3', ['scripts/check-version.py', ...args], {cwd: temp, stdio: 'pipe'});
  check('--tag', `v${version}`);
  assert.throws(() => check('--tag', 'v999.0.0'));
  fs.writeFileSync(path.join(temp, manifest), JSON.stringify({'.': '999.0.0'}));
  assert.throws(() => check());
  console.log('Release config passed: bump rules, package and lockfile updates, dependency preservation, and version mismatch rejection.');
} finally {
  fs.rmSync(temp, {recursive: true, force: true});
}
