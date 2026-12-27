// Makes a project with a very long chat, many 3D models and many pictures, for tests/speed.ps1.
// Everything in it is made up. Usage: node tests/heavy.mjs <new folder> [chat rows] [models] [pictures]
import { DatabaseSync } from 'node:sqlite'
import { createHash } from 'node:crypto'
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { deflateSync } from 'node:zlib'

const out = resolve(process.argv[2])
const [rows, models, pictures] = [4000, 40, 60].map((n, i) => Number(process.argv[3 + i] ?? n))
const demo = join(import.meta.dirname, 'demo')
const project = join(out, 'Heavy')
const assets = join(project, '.rovora', 'assets')
for (const folder of ['original', 'previews']) mkdirSync(join(assets, folder), { recursive: true })
mkdirSync(join(out, 'data'), { recursive: true })

let seed = 7
const random = () => ((seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff)

const table = Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1; return n >>> 0 })
const crc = bytes => { let c = 0xffffffff; for (const b of bytes) c = table[(c ^ b) & 255] ^ (c >>> 8); return (c ^ 0xffffffff) >>> 0 }
function png(w, h) {
    const [r, g, b] = [random(), random(), random()].map(v => v * 255)
    const raw = Buffer.alloc((w * 4 + 1) * h)
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
        const at = y * (w * 4 + 1) + 1 + x * 4, inside = Math.hypot(x - w / 2, y - h / 2) < h * 0.42
        raw[at] = r * (0.5 + x / w / 2); raw[at + 1] = g * (0.5 + y / h / 2); raw[at + 2] = b; raw[at + 3] = inside ? 255 : 0
    }
    const part = (kind, data) => {
        const body = Buffer.concat([Buffer.from(kind), data]), all = Buffer.alloc(body.length + 8)
        all.writeUInt32BE(data.length); body.copy(all, 4); all.writeUInt32BE(crc(body), body.length + 4)
        return all
    }
    const head = Buffer.alloc(13); head.writeUInt32BE(w); head.writeUInt32BE(h, 4); head.set([8, 6, 0, 0, 0], 8)
    return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), part('IHDR', head), part('IDAT', deflateSync(raw, { level: 1 })), part('IEND', Buffer.alloc(0))])
}

const manifest = {}
const add = (id, name, category, file, width, height, bytes) => manifest[id] = {
    id, name, category, source: 'Speed test', creator: '', usageRights: 'Made for a speed test', sha256: createHash('sha256').update(bytes).update(id).digest('hex'),
    width, height, format: file.split('.').pop(), file, parent: null, recipe: 'made up', slice: null, robloxId: null, upload: 'local', moderation: '', studs: category === 'model' ? 3 : undefined, added: 1798120503,
}
const glb = join(demo, 'rovora/assets/original/voxelmushroom-2.glb')
for (let i = 0; i < models; i++) {
    const id = `model-${i}`
    copyFileSync(glb, join(assets, 'original', `${id}.glb`))
    writeFileSync(join(assets, 'previews', `${id}.png`), png(1080, 810))
    add(id, `Model ${i}`, 'model', `original/${id}.glb`, 0, 0, readFileSync(glb))
}
for (let i = 0; i < pictures; i++) {
    const [id, bytes] = [`picture-${i}`, png(1024, 1024)]
    writeFileSync(join(assets, 'original', `${id}.png`), bytes)
    add(id, `Picture ${i}`, 'icon', `original/${id}.png`, 1024, 1024, bytes)
}
writeFileSync(join(assets, 'manifest.json'), JSON.stringify(manifest, null, 2))

const words = 'the part script folder checks each coin before it moves into place while players join and values update again after every round'.split(' ')
const say = n => Array.from({ length: n }, () => words[(random() * words.length) | 0]).join(' ')
const code = '```lua\nlocal Players = game:GetService("Players")\nlocal function give(player: Player, coins: number)\n\tplayer.leaderstats.Coins.Value += coins\nend\n```'
const items = []
for (let i = 0; i < rows; i++) {
    const kind = i % 20
    if (kind === 0) items.push({ kind: 'user', text: say(24) })
    else if (kind === 5 || kind === 12) items.push({ kind: 'assistant', id: `a${i}`, text: `## Step ${i}\n\n${say(60)}\n\n- **${say(4)}**\n- \`${say(2)}\`\n- ${say(9)}\n\n${code}\n\n${say(40)}` })
    else if (kind === 18 && models) items.push({ kind: 'model', asset: `model-${((i / 20) | 0) % models}` })
    else if (kind === 9 && pictures) items.push({ kind: 'picture', id: `p${i}`, prompt: say(8), asset: `picture-${((i / 20) | 0) % pictures}`, error: null })
    else if (kind === 19) items.push({ kind: 'done', seconds: 84, tokens: 120000 })
    else items.push({ kind: 'tool', id: `t${i}`, name: 'command', detail: say(30), output: say(420), ok: true, ms: 1200 })
}
const db = new DatabaseSync(join(out, 'data', 'history.db'))
db.exec(/const MIGRATIONS[^"]*"([^"]*)"/.exec(readFileSync(join(import.meta.dirname, '../crates/project/src/store.rs'), 'utf8'))[1])
db.exec('PRAGMA user_version = 1; BEGIN')
db.prepare('INSERT INTO projects VALUES (?, ?, unixepoch())').run(project, 'Heavy')
db.prepare("INSERT INTO sessions (id, project, provider, title, updated) VALUES (1, ?, 'claude', 'Long chat', unixepoch())").run(project)
const put = db.prepare('INSERT INTO items VALUES (1, ?, ?)')
items.forEach((item, i) => put.run(i, JSON.stringify(item)))
db.exec('COMMIT')
db.close()
console.log(`${items.length} rows, ${(JSON.stringify(items).length / 1e6).toFixed(1)} MB, ${models} models, ${pictures} pictures`)
