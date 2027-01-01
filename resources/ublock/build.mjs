// Rebuild library.json from the uBlock Origin source named in pin.json.
//
//   node resources/ublock/build.mjs ARCHIVE            check the shipped file
//   node resources/ublock/build.mjs ARCHIVE --write    write it and its hash
//   node resources/ublock/build.mjs ARCHIVE --write --commit SHA   move the pin
//
// Nothing is downloaded. ARCHIVE is the file at pin.json's `archive` address.
// Upstream's code is copied as it is, only its container changes: scriptlets
// become entries in the JSON shape of adblock 0.14's `Resource`.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const [archive, ...flags] = process.argv.slice(2);
const write = flags.includes('--write');
const moved = flags.includes('--commit') ? flags[flags.indexOf('--commit') + 1] : undefined;
assert(archive, 'Name the downloaded source archive.');
assert(!moved || write, '--commit needs --write.');
assert(!moved || /^[0-9a-f]{40}$/.test(moved), 'Use the full commit.');

const sha256 = data => createHash('sha256').update(data).digest('hex');
const pinFile = join(here, 'pin.json');
const pin = JSON.parse(readFileSync(pinFile, 'utf8'));
const digest = sha256(readFileSync(archive));
if (moved) {
    pin.commit = moved;
    pin.archive = `https://codeload.github.com/gorhill/uBlock/tar.gz/${moved}`;
    pin.archive_sha256 = digest;
}
assert.equal(digest, pin.archive_sha256, 'This is not the pinned archive.');

const MIME = new Map([
    ['css', 'text/css'],
    ['fn', 'fn/javascript'],
    ['gif', 'image/gif'],
    ['html', 'text/html'],
    ['js', 'application/javascript'],
    ['json', 'application/json'],
    ['mp3', 'audio/mp3'],
    ['mp4', 'video/mp4'],
    ['png', 'image/png'],
    ['txt', 'text/plain'],
    ['xml', 'text/xml'],
]);
const mime = name => {
    // Upstream's `empty` has no extension and takes the type of the request.
    const type = name === 'empty' ? 'text/plain' : MIME.get(name.split('.').pop());
    assert(type, `Unknown type: ${name}`);
    return type;
};

// Extension pages that cannot work as a replacement for somebody's document.
const PAGES = new Set(['click2load.html']);

const dir = mkdtempSync(join(tmpdir(), 'mellow-ublock-'));
try {
    execFileSync('tar', ['xzf', archive, '-C', dir, '--strip-components=1',
        '--no-same-owner', `uBlock-${pin.commit}/src`, `uBlock-${pin.commit}/package.json`]);
    const load = path => import(pathToFileURL(join(dir, 'src/js', path)).href);
    const { builtinScriptlets } = await load('resources/scriptlets.js');
    const { default: redirects } = await load('redirect-resources.js');
    const library = [];
    const used = new Map();
    const claim = (ident, name) => {
        assert(!used.has(ident), `${ident} names both ${used.get(ident)} and ${name}`);
        used.set(ident, name);
    };
    const add = (name, aliases, type, body, more) => {
        claim(name, name);
        library.push({
            name,
            aliases: aliases.filter(alias => {
                // `abp-resource:` and the like stay. A repeated alias goes:
                // adblock refuses the whole entry if one name is taken.
                if (alias === name) { return false; }
                claim(alias, name);
                return true;
            }),
            kind: { mime: type },
            content: Buffer.from(body).toString('base64'),
            dependencies: more.dependencies,
            // The name is a promise too. Upstream 1.78.2 has no mark on
            // trusted-prevent-xhr.js, which would open it to every list.
            permission: more.trusted
                || [name, ...aliases].some(ident => ident.startsWith('trusted-')) ? 1 : 0,
            ...more.extra,
        });
    };
    for (const entry of builtinScriptlets) {
        const source = entry.fn.toString();
        const type = mime(entry.name);
        if (type === 'application/javascript') {
            // adblock calls a scriptlet by the name in its declaration.
            assert.match(source, /^function\s+[\w$]+\s*\(/, entry.name);
        }
        const known = new Set(['name', 'aliases', 'fn', 'dependencies', 'world',
            'requiresTrust', 'priority']);
        for (const key of Object.keys(entry)) {
            assert(known.has(key), `${entry.name} has a new property: ${key}`);
        }
        add(entry.name, [...new Set(entry.aliases ?? [])], type, source, {
            dependencies: entry.dependencies ?? [],
            trusted: entry.requiresTrust,
            // adblock ignores these. Upstream runs ISOLATED scriptlets in the
            // content script world, where the page cannot reach them, and
            // scriptlets with a higher priority before the others.
            extra: {
                ...(entry.world === 'ISOLATED' ? { world: 'ISOLATED' } : {}),
                ...(entry.priority ? { priority: entry.priority } : {}),
            },
        });
    }
    const TEXT = /\.(css|html|js|json|txt|xml)$/;
    for (const [name, details] of redirects) {
        if (PAGES.has(name)) { continue; }
        assert(details.params === undefined, `${name} takes parameters`);
        let body = readFileSync(join(dir, 'src/web_accessible_resources', name));
        if (TEXT.test(name)) {
            // The same edit as upstream's removeTopCommentBlock.
            body = body.toString('utf8').replace(/^\/\*[\S\s]+?\*\/\s*/g, '');
            assert(!/\{\{\d\}\}/.test(body), `${name} is a template`);
        }
        add(name, [].concat(details.alias ?? []), mime(name), body, {
            dependencies: [],
            trusted: details.requiresTrust,
        });
    }
    const names = new Set(library.map(entry => entry.name));
    for (const entry of library) {
        for (const dependency of entry.dependencies) {
            assert(names.has(dependency), `${entry.name} needs ${dependency}`);
        }
    }
    library.sort((a, b) => a.name < b.name ? -1 : 1);
    const text = `[\n${library.map(entry => JSON.stringify(entry)).join(',\n')}\n]\n`;
    const result = sha256(text);
    const file = join(here, 'library.json');
    if (write) {
        pin.library_sha256 = result;
        writeFileSync(file, text);
        writeFileSync(pinFile, `${JSON.stringify(pin, null, 2)}\n`);
    } else {
        assert.equal(result, pin.library_sha256, 'The rebuilt library differs from the pin.');
        assert.equal(sha256(readFileSync(file)), pin.library_sha256, 'library.json was changed.');
    }
    const scriptlets = library.filter(entry => builtinScriptlets.some(s => s.name === entry.name));
    console.log(JSON.stringify({
        bytes: text.length,
        library_sha256: result,
        resources: library.length,
        scriptlets: scriptlets.filter(s => s.kind.mime === 'application/javascript').length,
        functions: scriptlets.filter(s => s.kind.mime === 'fn/javascript').length,
        redirects: library.length - scriptlets.length,
        trusted: library.filter(s => s.permission).length,
        isolated: library.filter(s => s.world).map(s => s.name),
    }, null, 2));
} finally {
    rmSync(dir, { recursive: true, force: true });
}
