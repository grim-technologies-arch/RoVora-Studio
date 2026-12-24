// Writes the licence texts of every crate in the Windows program to dist/licenses.txt.
import { execFileSync } from 'node:child_process';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const meta = JSON.parse(execFileSync('cargo', ['metadata', '--locked', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc'], { maxBuffer: 1 << 28 }));
const nodes = new Map(meta.resolve.nodes.map(n => [n.id, n]));
const seen = new Set(), todo = meta.packages.filter(p => p.name === 'rovora-studio' || p.name === 'rovora-app').map(p => p.id);
if (!todo.length) throw Error('The app crate was not found');
while (todo.length) {
  const id = todo.pop();
  if (seen.has(id)) continue;
  seen.add(id);
  // Development and build dependencies are not part of the program.
  for (const d of nodes.get(id).deps) if (d.dep_kinds.some(k => k.kind === null)) todo.push(d.pkg);
}

const texts = new Map(), bare = [];
const crates = meta.packages.filter(p => seen.has(p.id) && p.source).sort((a, b) => a.name.localeCompare(b.name));
for (const p of crates) {
  const dir = dirname(p.manifest_path);
  const files = readdirSync(dir, { withFileTypes: true }).filter(f => f.isFile() && /^(licen[sc]e|copying|notice|unlicense|copyright)/i.test(f.name)).map(f => join(dir, f.name));
  if (p.license_file && !files.length) files.push(join(dir, p.license_file));
  if (!files.length) bare.push(p);
  for (const f of files) {
    const text = readFileSync(f, 'utf8').replace(/\r\n/g, '\n').trim();
    texts.set(text, [...(texts.get(text) ?? []), `${p.name} ${p.version}`]);
  }
}
const line = '='.repeat(80);
const out = [`Third-party software in RoVora Studio\n\n${crates.map(p => `${p.name} ${p.version} (${p.license ?? 'see text'}) ${p.repository ?? ''}`.trim()).join('\n')}`];
if (bare.length) out.push(`These crates carry no licence file. They are used under the licence they declare:\n\n${bare.map(p => `${p.name} ${p.version}: ${p.license ?? 'none declared'}${p.authors.length ? `, by ${p.authors.map(a => a.replace(/ *<.*>/, '')).join(', ')}` : ''}`).join('\n')}`);
for (const [text, names] of texts) out.push(`${[...new Set(names)].join(', ')}\n\n${text}`);
mkdirSync('dist', { recursive: true });
writeFileSync('dist/licenses.txt', out.join(`\n\n${line}\n\n`) + '\n');
console.log(`${crates.length} crates, ${texts.size} texts, ${bare.length} without a file`);
const odd = crates.filter(p => /GPL|SSPL|BUSL/i.test(p.license ?? '') || !p.license);
if (odd.length) console.log('Check: ' + odd.map(p => `${p.name} (${p.license})`).join(', '));
