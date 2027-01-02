#!/usr/bin/env python3
"""Offline PRODUCT-CHECK stand: the phone's own SMART chain (composeApp SmartStandRunner, the assets this
checkout ships) planning queues from a copy of the owner's phone state.

L1 product check only: it shows whether the owner would HEAR a problem. Its numbers never feed fitting, choosing or
gates (fixes are chosen on FIT / FMA). The owner's data stays on this machine; nothing of it goes into git.

    python3 tools/diagnostics/smart_stand.py run  [--state DIR] [--build-id ID]
    python3 tools/diagnostics/smart_stand.py diff BUILD_A BUILD_B
    python3 tools/diagnostics/smart_stand.py fidelity [--since EPOCH_MS]

run:  needs NumPy and rustup toolchain 1.98.0. It prepares the library from STATE
      (default: the newest ~/Documents/LJ/phone-state/<copy> with files/), fixes the seed
      set once (~/Documents/LJ/phone-state/stand/seeds.tsv, ~150 stratified seeds + the known problem seeds; never
      re-drawn, so builds compare on the same seeds), runs the JVM stand (CORE and FULL, three presses 10 min apart,
      40-row queues with the controllers' top-ups) and writes ~/Documents/LJ/phone-state/stand/<build-id>/
      queues.md, metrics.md and metrics.tsv. The chain has no ranker families, so family-based
      metrics are unavailable. Energy comes from the matching snapshot when one exists.
diff: side-by-side metrics and queues of two builds on the same seeds -> stand/diff-<A>-vs-<B>.md.
fidelity: legacy ranker builds only. Replays the logged presses and counts exact positions -> stand/fidelity.txt.
"""
import argparse, collections, datetime, hashlib, json, math, os, random, re, subprocess, sys, unicodedata
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
ML = REPO / 'androidApp/src/main/assets/ml'
RANKERS = ('smart_ranker.json', 'smart_ranker_full.json')
STATE_HOME = Path.home() / 'Documents/LJ/phone-state'
STAND = STATE_HOME / 'stand'
SEEDS = STAND / 'seeds.tsv'
# Fast 3.1's near family pairs (serving/family_near_fast31.json): "near keep" counts these as staying in the mood.
NEAR = {frozenset(p) for p in [('pop', 'rnb'), ('pop', 'dance'), ('pop', 'rock'), ('pop', 'folk'), ('pop', 'latin'), ('pop', 'reggae'),
                                ('rnb', 'dance'), ('rnb', 'reggae'), ('rnb', 'jazz'), ('rock', 'metal'), ('rock', 'folk'),
                                ('dance', 'latin'), ('reggae', 'latin'), ('jazz', 'classical'), ('classical', 'soundtrack')]}
PROBLEM_SEEDS = [('Nelly', 'Dilemma'), ('Mountain Realm', ''), ('Lady Gaga', 'Bad Romance'), ('Nightcrawlers', 'Push the Feeling On')]
FAMILY_BUCKETS = ['rap', 'rnb', 'pop', 'rock', 'dance', 'soundtrack', 'classical', 'other']
KIDS = re.compile(r'kids|children|детск|nursery|lullab|chipmunk|disney|cartoon|мульт', re.I)
OST = re.compile(r'soundtrack|\bost\b|score|game|anime|film|video game|musical', re.I)
sys.path.insert(0, str(REPO / 'tools'))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import smart_queues as SQ    # MediaStore parsing, content keys


def index_file(state):
    """The copy's audio index file: the segment manifest (SegmentedIndexStore, `smart_index.<version>.manifest.bin`) when
    there is one, else the per-encoder single file (`smart_index.<version>.bin`), else the legacy single file."""
    version = (ML / 'embedding_version.txt').read_text().strip()
    stem = 'smart_index.' + ''.join(c if (c.isalnum() or c in '-_.') else '_' for c in version)
    for name in (stem + '.manifest.bin', stem + '.bin'):
        p = state / 'files' / name
        if p.is_file(): return p
    return state / 'files/smart_index.bin'


def index_rows(state):
    """The audio index's rows in the engine's order: a segmented set read through its manifest, else one file."""
    path = index_file(state)
    if not path.name.endswith('.manifest.bin'): return read_ljix(path)
    version, _, entries = read_ljix(path, with_failures=True)
    stem = path.name[:-len('.manifest.bin')]
    rows, seen, k = [], set(), 0
    while ('segment.%d' % k) in entries:
        number = int(entries['segment.%d' % k].split(':')[0])
        for tid, vec in read_ljix(path.parent / ('%s.s%06d.bin' % (stem, number)))[1]:
            if tid not in seen: seen.add(tid); rows.append((tid, vec))
        k += 1
    return version, rows


def newest_state():
    copies = sorted(p for p in STATE_HOME.glob('*/') if index_file(p).is_file())
    if not copies: raise SystemExit(f'no phone-state copy with files/ under {STATE_HOME}')
    return copies[-1]


def clean(v):
    if v is None or v == '<unknown>' or not v.strip(): return ''
    return v.replace('\t', ' ').replace('\n', ' ').replace('\r', ' ')


def prepare(state, work):
    """library.tsv in SmartStandRunner's columns: what the phone's MediaStore scan gives (IS_MUSIC, minus hidden and
    SMART-excluded tracks)."""
    media = SQ.parse_mediastore(state / 'mediastore.txt')
    sizes = SQ.sizes_from_identities(state / 'files/track-identities-v1.txt')
    revisions = revisions_from_identities(state / 'files/track-identities-v1.txt')
    hidden = set()
    for name in ('hidden_tracks.txt',):
        p = state / 'files' / name
        if p.is_file(): hidden |= {l.strip() for l in p.read_text().splitlines() if l.strip()}
    p = state / 'files/smart_exclusions.txt'
    if p.is_file():
        for l in p.read_text().splitlines():
            if l.startswith('T:'):
                try: hidden.add(bytes.fromhex(l[2:].strip()).decode())
                except ValueError: pass
    rows = []
    for mid, r in media.items():
        if (r.get('is_music') or '0') == '0' or mid in hidden: continue
        data = r.get('_data') or ''
        rel = data[len(SQ.STORAGE_ROOT):] if data.startswith(SQ.STORAGE_ROOT) else data.lstrip('/')
        folder, _, name = rel.rpartition('/')
        size = int(r['_size']) if (r.get('_size') or '').isdigit() else sizes.get(mid)
        year = r.get('year') if (r.get('year') or '').isdigit() and int(r['year']) > 0 else ''
        dur = r.get('duration') if (r.get('duration') or '').isdigit() and int(r['duration']) > 0 else ''
        rows.append('\t'.join([mid, clean(r.get('title')), clean(r.get('artist')), clean(r.get('album')),
                               clean(r.get('album_artist')), clean(r.get('genre')), dur, year, str(size or ''),
                               folder, name, (r.get('volume_name') or 'external_primary').lower(), revisions.get(mid, '')]))
    work.mkdir(parents=True, exist_ok=True)
    (work / 'library.tsv').write_text('\n'.join(rows) + '\n', encoding='utf-8')
    # GenreEnrichment's cache (the tag facts MediaStore loses), as the app stored it in its settings.
    import xml.etree.ElementTree as ET
    prefs = state / 'shared_prefs/app_settings.xml'
    payload = ''
    if prefs.is_file():
        for e in ET.parse(prefs).getroot():
            if e.get('name') == 'track_genres_v1': payload = e.text or ''
    (work / 'track_genres.txt').write_text(payload, encoding='utf-8')
    link = work / 'files'
    if link.is_symlink() or link.exists(): link.unlink()
    link.symlink_to((state / 'files').resolve())
    return {r.split('\t')[0]: r.split('\t') for r in rows}


def revisions_from_identities(path):
    """media id → the android-mediastore-v1:<size>:<mtime>:<generation> source revision the app's descriptors carry."""
    out = {}
    p = Path(path)
    if not p.is_file(): return out
    for line in p.read_text().splitlines()[2:]:
        f = line.split('|')
        try: out[bytes.fromhex(f[0]).decode()] = bytes.fromhex(f[5]).decode()
        except (ValueError, IndexError): pass
    return out


def read_ljix(path, with_failures=False):
    """FileIndexStore's LJIX v2/v3/v4 snapshot (v4: halves): (model version, [(id, float32 vector)]) in file order, and
    with `with_failures` the failure entries too (the segment manifest keeps its fields there)."""
    import struct
    b = Path(path).read_bytes(); o = 0
    def i32():
        nonlocal o; v = struct.unpack_from('>i', b, o)[0]; o += 4; return v
    def utf():
        nonlocal o; n = i32()
        if n < 0: return None
        v = b[o:o + n].decode('utf-8'); o += n; return v
    assert i32() == 0x4C4A4958, path
    fmt = i32(); assert fmt in (2, 3, 4), path
    version = utf(); dim = i32(); count = i32()
    rows = []
    for _ in range(count):
        tid = utf()
        if fmt == 4: vec = struct.unpack_from(f'>{dim}e', b, o); o += 2 * dim
        else: vec = struct.unpack_from(f'>{dim}f', b, o); o += 4 * dim
        utf()
        rows.append((tid, vec))
    if not with_failures: return version, rows
    failures = {}
    if fmt >= 3:
        for _ in range(i32()):
            k = utf(); failures[k] = utf()
    return version, rows, failures


def semantics(state, work):
    """semantics.tsv: the shipped semantic head (universal_semantic_head.onnx) on every indexed vector, as the phone's
    engine computes it (the chain stand's backend serves these)."""
    out = work / 'semantics.tsv'
    head = ML / 'universal_semantic_head.onnx'
    # Invalidate scores cached by earlier engines, including on an unchanged index.
    stamp = hashlib.sha256(b'lj-infer-v1' + head.read_bytes() + index_file(state).read_bytes()).hexdigest()[:16]
    if out.is_file() and (work / 'semantics.stamp').is_file() and (work / 'semantics.stamp').read_text() == stamp: return
    import numpy as np
    from lj_inference import semantic_scores
    version, rows = index_rows(state)
    expected = (ML / 'embedding_version.txt').read_text().strip()
    if version != expected or not rows:
        raise ValueError(f'Expected a non-empty audio index for {expected}, got {version!r} ({len(rows)} rows)')
    x = np.array([v for _, v in rows], dtype=np.float32)
    x = x / np.maximum(np.linalg.norm(x, axis=1, keepdims=True), 1e-12)   # the engine's stored unit vectors
    y = semantic_scores(head, x)
    out.write_text(''.join(t + '\t' + '\t'.join(repr(float(v)) for v in r) + '\n' for (t, _), r in zip(rows, y)))
    (work / 'semantics.stamp').write_text(stamp)


def chain_facts(state, work):
    """The current JVM chain has no ranker taxonomy. Preserve missing families as unknown."""
    version = (ML / 'semantic_version.txt').read_text().splitlines()[0] + '-' + (ML / 'embedding_version.txt').read_text().strip()
    path = state / 'files' / f'smart_energy.{version}.bin'
    if not path.is_file(): path = state / 'files/smart_energy.bin'
    energies = {}
    if path.is_file():
        actual, rows = read_ljix(path)
        if actual == version: energies = {tid: str(vec[0]) for tid, vec in rows}
    ids = (line.split('\t', 1)[0] for line in (work / 'semantics.tsv').read_text().splitlines())
    return {tid: {'hasVector': 'true', 'family': '', 'e': energies.get(tid, '')} for tid in ids}


def script(s):
    s = s or ''
    if re.search(r'[Ѐ-ӿ]', s): return 'cyrillic'
    if re.search(r'[぀-ヿ一-鿿가-힯]', s): return 'cjk'
    if re.search(r'[A-Za-z]', s): return 'latin'
    return 'other'


def choose_seeds(lib, facts):
    """~150 seeds, stratified by family bucket × energy tercile, with script and tagged/untagged spread; plus the
    problem seeds. Salted, fixed once (seeds.tsv), so every build is compared on the same list."""
    rng = random.Random(20261020)
    es = sorted(float(f['e']) for f in facts.values() if f['e'])
    t1, t2 = (es[len(es) // 3], es[2 * len(es) // 3]) if es else (0, 0)
    cells = collections.defaultdict(list)
    for tid, row in lib.items():
        f = facts.get(tid)
        if not f or f['hasVector'] != 'true': continue
        fam = f['family'] if f['family'] in FAMILY_BUCKETS else 'other'
        e = float(f['e']) if f['e'] else None
        terc = 'unknown' if e is None else ('low' if e < t1 else 'mid' if e < t2 else 'high')
        cells[(fam, terc)].append(tid)
    chosen = []
    # The chain has fewer cells because it has no ranker family labels.
    has_families = any(f['family'] for f in facts.values())
    for key in sorted(cells):
        ids = sorted(cells[key])
        rng.shuffle(ids)
        if has_families:
            # Preserve the historic ranker stratification.
            ids.sort(key=lambda t: (script(lib[t][1] + lib[t][2]) == 'latin', bool(lib[t][5])))
        chosen += ids[:6 if has_families else 150]
    rng.shuffle(chosen)
    chosen = chosen[:150]
    for artist, title in PROBLEM_SEEDS:
        for tid, row in sorted(lib.items()):
            if artist.lower() in row[2].lower() and title.lower() in row[1].lower():
                if tid not in chosen: chosen.append(tid)
                break
    return chosen


def build_id(engine='chain'):
    sha = subprocess.run(['git', 'rev-parse', '--short=8', 'HEAD'], cwd=REPO, capture_output=True, text=True).stdout.strip()
    dirty = subprocess.run(['git', 'status', '--porcelain', '--', 'core', 'composeApp', 'androidApp/src/main/assets'],
                           cwd=REPO, capture_output=True, text=True).stdout.strip()
    assets = ('mnv4_audio.onnx', 'universal_semantic_head.onnx') if engine == 'chain' else RANKERS
    models = ''.join(hashlib.sha256((ML / n).read_bytes()).hexdigest()[:4] for n in assets)
    return f"{sha}{'-dirty' if dirty else ''}-m{models}"


def read_facts(path):
    lines = Path(path).read_text().splitlines()
    head = lines[0].split('\t')
    return {l.split('\t')[0]: dict(zip(head, l.split('\t'))) for l in lines[1:] if l}


def require_rankers():
    if not all((ML / name).is_file() for name in RANKERS):
        raise SystemExit('This operation requires the legacy ranker models. Use "run --engine chain" on this checkout.')


def run(args):
    if args.engine == 'ranker': require_rankers()
    state = Path(args.state) if args.state else newest_state()
    bid = args.build_id or (('chain-' if args.engine == 'chain' else '') + build_id(args.engine) + ('-as2' if args.as2 else '')
                            + ('-nopl' if args.no_playlists else '') + (f'-v{args.variety:g}' if args.variety is not None else '')
                            + (f'-s{args.seeds}' if args.seeds else ''))
    if args.as2: os.environ['LJ_STAND_AS2'] = '1'
    if args.no_playlists: os.environ['LJ_STAND_PLAYLISTS'] = '0'
    if args.variety is not None: os.environ['LJ_STAND_VARIETY'] = str(args.variety)
    if args.seeds: os.environ['LJ_STAND_SEEDS'] = str(args.seeds)
    out = STAND / bid
    work = STAND / 'input'
    lib = prepare(state, work)
    if args.engine == 'chain':
        semantics(state, work)
        facts = chain_facts(state, work)
    if not SEEDS.is_file():
        if args.engine == 'ranker':
            (work / 'seeds.tsv').write_text('')
            gradle(work, STAND / '_facts')
            facts = read_facts(STAND / '_facts/facts.tsv')
        SEEDS.write_text('\n'.join(choose_seeds(lib, facts)) + '\n')
        print(f'seed set fixed: {SEEDS} ({len(SEEDS.read_text().split())} seeds)')
    (work / 'seeds.tsv').write_text(SEEDS.read_text())
    gradle(work, out, engine=args.engine)
    if args.engine == 'chain':
        (out / 'facts.tsv').write_text('id\thasVector\tfamily\te\n' + ''.join(
            f"{tid}\ttrue\t\t{f['e']}\n" for tid, f in facts.items()))
    (out / 'state.txt').write_text(f'state {state}\nbuild {bid}\nran {datetime.datetime.now().isoformat(timespec="seconds")}\n')
    report(out, lib)
    print(f'stand -> {out}')


def gradle(work, out, engine='ranker'):
    env = dict(os.environ, LJ_STAND_DIR=str(work), LJ_STAND_OUT=str(out), LJ_STAND_ENGINE=engine)
    r = subprocess.run(['./gradlew', '--no-daemon', '--offline', '-q', ':composeApp:testAndroidHostTest',
                        '--tests', '*SmartStandRunner*', '--rerun'], cwd=REPO, env=env)
    if r.returncode != 0: raise SystemExit('stand runner failed (see the gradle output above)')


def metrics_of(q, lib, facts, seed):
    picks = [p['id'] for p in q['picks']]
    rows = [lib.get(i) for i in picks]
    artist = lambda r: (r[2] or '').lower().split(' feat')[0].split(' ft.')[0].split(',')[0].split(' & ')[0].strip() if r else ''
    arts = [artist(r) for r in rows]
    cnt = collections.Counter(a for a in arts if a)
    share = max(cnt.values()) / len(arts) if cnt and arts else 0.0
    axa = sum(1 for i in range(2, len(arts)) if arts[i] and arts[i] == arts[i - 2] and arts[i - 1] != arts[i])
    # Same-artist runs, the seed counting as the queue's start (what the listener hears).
    seq = [artist(lib.get(seed))] + arts
    runs, cur = [], 1
    for i in range(1, len(seq)):
        if seq[i] and seq[i] == seq[i - 1]: cur += 1
        else: runs.append(cur); cur = 1
    runs.append(cur)
    max_run = max(runs) if runs else 0
    run3 = sum(1 for x in runs if x >= 3)
    sf = (facts.get(seed) or {}).get('family') or ''
    def keep(a, b):
        seg = picks[a:b]
        if not seg or not sf: return float('nan')
        return sum(1 for i in seg if (facts.get(i) or {}).get('family') == sf) / len(seg)
    def near_keep(a, b):
        seg = picks[a:b]
        if not seg or not sf: return float('nan')
        def ok(i):
            f = (facts.get(i) or {}).get('family')
            return f == sf or (f and frozenset((f, sf)) in NEAR)
        return sum(1 for i in seg if ok(i)) / len(seg)
    se = (facts.get(seed) or {}).get('e')
    es = [float((facts.get(i) or {}).get('e')) for i in picks if (facts.get(i) or {}).get('e')]
    drift = (sum(es[-10:]) / len(es[-10:]) - float(se)) if (se and len(es) >= 10) else float('nan')
    titles = [re.sub(r'\s*[\(\[].*?[\)\]]', '', (r[1] if r else '')).strip().lower() for r in rows]
    same_song = len(titles) - len(set(t for t in titles if t)) - sum(1 for t in titles if not t)
    durs = [int(r[6]) for r in rows if r and r[6]]
    short = sum(1 for d in durs if d < 90_000)
    long_ = sum(1 for d in durs if d > 10 * 60_000)
    seed_row = lib.get(seed)
    seed_ost = bool(seed_row and (OST.search(seed_row[5] or '') or KIDS.search((seed_row[3] or '') + (seed_row[5] or ''))))
    ost = 0 if seed_ost else sum(1 for r in rows if r and (OST.search(r[5] or '') or KIDS.search((r[3] or '') + ' ' + (r[5] or ''))))
    return {'n': len(picks), 'maxArtistShare': share, 'AxA': axa, 'maxRun': max_run, 'run3': run3, 'keep1_5': keep(0, 5), 'keep8_20': keep(7, 20),
            'keep21_40': keep(20, 40), 'nearKeep1_20': near_keep(0, 20), 'nearKeep21_40': near_keep(20, 40), 'energyDrift': drift, 'sameSong': same_song, 'short': short, 'long': long_,
            'ostInNonOst': ost}


def report(out, lib):
    facts = read_facts(out / 'facts.tsv')
    queues = [json.loads(l) for l in (out / 'queues.jsonl').read_text().splitlines() if l]
    by = collections.defaultdict(dict)
    for q in queues: by[(q['seed'], q['mode'])][q['press']] = q
    def name(i):
        r = lib.get(i); return f"{r[2] or '?'} – {r[1] or '?'}" if r else i
    md = [f'# SMART stand — {out.name}', '', 'L1 product check only (what the owner would hear); never fitting / choosing /',
          'gate input. Local; not in git.', '', (out / 'build.txt').read_text().replace('\n', ' · '), '']
    tsv = ['seed\tmode\tpress\t' + '\t'.join(['n', 'maxArtistShare', 'AxA', 'maxRun', 'run3', 'keep1_5', 'keep8_20', 'keep21_40',
                                                'nearKeep1_20', 'nearKeep21_40',
                                                'energyDrift', 'sameSong', 'short', 'long', 'ostInNonOst', 'repressOverlap'])]
    agg = collections.defaultdict(lambda: collections.defaultdict(list))
    for (seed, mode), presses in sorted(by.items(), key=lambda kv: (name(kv[0][0]), kv[0][1])):
        sf = (facts.get(seed) or {}).get('family') or '—'
        md += [f'## {name(seed)} · {mode} · family {sf} · e {(facts.get(seed) or {}).get("e") or "?"}', '']
        first = [p['id'] for p in presses.get(0, {'picks': []})['picks']][:20]
        for k in sorted(presses):
            q = presses[k]
            m = metrics_of(q, lib, facts, seed)
            ids = [p['id'] for p in q['picks']]
            m['repressOverlap'] = (len(set(ids[:20]) & set(first)) / 20) if k > 0 else float('nan')
            for key, v in m.items():
                if not (isinstance(v, float) and math.isnan(v)): agg[(mode, k)][key].append(v)
            tsv.append(f'{seed}\t{mode}\t{k}\t' + '\t'.join(f'{m[c]:.3f}' if isinstance(m[c], float) else str(m[c])
                                                          for c in tsv[0].split('\t')[3:]))
            md.append(f"**press {k}** (`{q['model']}`) · artist share {m['maxArtistShare']:.2f} · A-x-A {m['AxA']} · "
                      f"max run {m['maxRun']} · runs≥3 {m['run3']} · "
                      f"keep {m['keep1_5']:.2f}/{m['keep8_20']:.2f}/{m['keep21_40']:.2f} · e drift {m['energyDrift']:+.3f} · "
                      f"same song {m['sameSong']} · short {m['short']} long {m['long']} · OST {m['ostInNonOst']}"
                      + (f" · re-press overlap {m['repressOverlap']:.2f}" if k else ''))
            md.append('')
            md += [f"{i + 1}. {name(p['id'])} · {(facts.get(p['id']) or {}).get('family') or '—'} · {p['source']}"
                   + (' · top-up' if str(p.get('plan')) not in ('0', '?') else '') for i, p in enumerate(q['picks'])]
            md.append('')
    (out / 'queues.md').write_text('\n'.join(md) + '\n', encoding='utf-8')
    (out / 'metrics.tsv').write_text('\n'.join(tsv) + '\n')
    cols = ['maxArtistShare', 'AxA', 'maxRun', 'run3', 'keep1_5', 'keep8_20', 'keep21_40', 'nearKeep1_20', 'nearKeep21_40', 'energyDrift', 'sameSong', 'short', 'long',
            'ostInNonOst', 'repressOverlap']
    mm = [f'# Stand metrics — {out.name}', '', 'Means over seeds (L1 product check only).', '',
          '| mode | press | seeds | ' + ' | '.join(cols) + ' |', '|' + '---|' * (3 + len(cols))]
    for (mode, k), d in sorted(agg.items()):
        mm.append(f'| {mode} | {k} | {len(d["n"])} | ' + ' | '.join(
            (f'{sum(d[c]) / len(d[c]):.3f}' if d.get(c) else '—') for c in cols) + ' |')
    (out / 'metrics.md').write_text('\n'.join(mm) + '\n')
    print('\n'.join(mm))


def fidelity(args):
    """Replays the copy's logged presses planned by the models this checkout ships (same name), each with the phone's
    log, history and press count at that moment, and counts exact positions: the stand is trusted only when they match."""
    require_rankers()
    state = Path(args.state) if args.state else newest_state()
    work = STAND / 'input'
    lib = prepare(state, work)
    media = SQ.parse_mediastore(state / 'mediastore.txt')
    sizes = SQ.sizes_from_identities(state / 'files/track-identities-v1.txt')
    h2id = {SQ.content_hash(SQ.content_key(r, sizes.get(m))): m for m, r in media.items() if sizes.get(m)}
    seed_of = {h[:12]: m for h, m in h2id.items()}
    names = {json.loads((ML / n).read_text())['name'].replace('§', '_'): n for n in RANKERS}
    queues = collections.OrderedDict()
    for l in (state / 'files/smart_impressions.log').read_text().splitlines():
        p = l.split('|')
        if p[0] != 'si1' or len(p) != 12 or p[3] != '0' or p[11] not in names: continue
        queues.setdefault(p[2], (p[11], []))[1].append((int(p[4]), h2id.get(p[5])))
    specs, logged = [], []
    for qid, (model, rows) in queues.items():
        seed_hash, press, start = qid.split('.')
        if seed_hash not in seed_of or int(start) < args.since: continue
        specs.append(f"{seed_of[seed_hash]}:{start}:{press}:{1 if names[model] == 'smart_ranker_full.json' else 0}")
        logged.append((qid, [t for _, t in sorted(rows)]))
    if not specs: raise SystemExit('no logged press of the shipped models in this copy')
    out = STAND / '_replay'
    for f in out.glob('replay-*.txt'): f.unlink()
    env = dict(os.environ, LJ_STAND_DIR=str(work), LJ_STAND_OUT=str(out), LJ_STAND_REPLAY=','.join(specs))
    subprocess.run(['./gradlew', '--no-daemon', '--offline', '-q', ':composeApp:testAndroidHostTest', '--tests',
                    '*SmartStandRunner*', '--rerun'], cwd=REPO, env=env, check=True)
    total = exact = 0
    lines = []
    for i, (qid, rows) in enumerate(logged):
        got = (out / f'replay-{i}.txt').read_text().split()
        same = sum(a == b for a, b in zip(rows, got))
        total += len(rows); exact += same
        lines.append(f'{qid}\t{same}/{len(rows)}')
    report_ = f'fidelity: {exact}/{total} positions over {len(logged)} logged presses of the shipped models'
    (STAND / 'fidelity.txt').write_text(report_ + '\n' + '\n'.join(lines) + '\n')
    print(report_)
    return exact, total


SCORE_COLS = [('maxRun', 'max run'), ('run3', 'runs≥3'), ('AxA', 'A-x-A'), ('keep1_5', 'keep 1–5'), ('keep8_20', 'keep 8–20'),
              ('keep21_40', 'keep 21–40'), ('nearKeep1_20', 'near keep 1–20'), ('nearKeep21_40', 'near keep 21–40'),
              ('energyDrift', 'e drift'), ('ostInNonOst', 'OST in non-OST'),
              ('short', 'short'), ('long', 'long'), ('sameSong', 'same song')]
SAMPLE_SEEDS = PROBLEM_SEEDS


def scoreboard(args):
    """SCOREBOARD.md: one row per registered build (stand/scoreboard.json, oldest first) on the fixed seeds, CORE and
    FULL press-0 means plus re-press overlap, and the first 15 picks of the problem seeds per build."""
    reg = STAND / 'scoreboard.json'
    builds = json.loads(reg.read_text()) if reg.is_file() else []
    if args.add:
        label, run_ = args.add
        builds = [b for b in builds if b['run'] != run_] + [{'label': label, 'run': run_}]
        reg.write_text(json.dumps(builds, indent=1) + '\n')
    lib = {l.split('\t')[0]: l.split('\t') for l in (STAND / 'input/library.tsv').read_text().splitlines() if l}
    def means(run_):
        rows = [l.split('\t') for l in (STAND / run_ / 'metrics.tsv').read_text().splitlines()]
        head, rows = rows[0], rows[1:]
        out = collections.defaultdict(lambda: collections.defaultdict(list))
        for r in rows:
            d = dict(zip(head, r))
            for c, _ in SCORE_COLS + [('repressOverlap', '')]:
                v = float(d[c])
                if not math.isnan(v): out[(d['mode'], d['press'])][c].append(v)
        return {k: {c: sum(v) / len(v) for c, v in d.items() if v} for k, d in out.items()}
    md = ['# SMART stand scoreboard', '', 'L1 product check only (what the owner would hear on his own library); never fitting /',
          'choosing / gate input. Same 139 fixed seeds for every build; press-0 means over 40-row queues; re-press = top-20',
          'overlap of presses 2 and 3 with press 1 (lower = fresher). Local file, not in git.', '']
    for mode in ('CORE', 'FULL'):
        md += [f'## {mode}', '', '| build | ' + ' | '.join(n for _, n in SCORE_COLS) + ' | re-press 2 / 3 |',
               '|---|' + '---|' * (len(SCORE_COLS) + 1)]
        for b in builds:
            m = means(b['run'])
            p0 = m.get((mode, '0'))
            if not p0: continue
            rp = ' / '.join(f"{m.get((mode, k), {}).get('repressOverlap', float('nan')):.2f}" for k in ('1', '2'))
            md.append(f"| {b['label']} | " + ' | '.join(f'{p0.get(c, float("nan")):.2f}' for c, _ in SCORE_COLS) + f' | {rp} |')
        md.append('')
    md += ['## Listener samples (CORE, press 1, first 15)', '']
    seed_ids = []
    for artist, title in SAMPLE_SEEDS:
        for tid, row in sorted(lib.items()):
            if artist.lower() in row[2].lower() and title.lower() in row[1].lower(): seed_ids.append(tid); break
    for sid in seed_ids:
        md += [f"### {lib[sid][2]} – {lib[sid][1]}", '']
        for b in builds:
            q = next((json.loads(l) for l in (STAND / b['run'] / 'queues.jsonl').read_text().splitlines()
                      if l and json.loads(l)['seed'] == sid and json.loads(l)['mode'] == 'CORE' and json.loads(l)['press'] == 0), None)
            if q is None: continue
            picks = [f"{lib[p['id']][2]} – {lib[p['id']][1]}" if p['id'] in lib else p['id'] for p in q['picks'][:15]]
            md += [f"**{b['label']}**", ''] + [f'{i + 1}. {t}' for i, t in enumerate(picks)] + ['']
    (STAND / 'SCOREBOARD.md').write_text('\n'.join(md) + '\n', encoding='utf-8')
    print(f"scoreboard: {len(builds)} builds -> {STAND / 'SCOREBOARD.md'}")


def rereport(args):
    """Recomputes queues.md / metrics from a run's queues.jsonl (after a metrics change), with no re-planning."""
    lib = {l.split('\t')[0]: l.split('\t') for l in (STAND / 'input/library.tsv').read_text().splitlines() if l}
    report(STAND / args.build, lib)


def diff(args):
    a, b = STAND / args.a, STAND / args.b
    lib = {l.split('\t')[0]: l.split('\t') for l in (STAND / 'input/library.tsv').read_text().splitlines() if l}
    def load(d): return {(q['seed'], q['mode'], q['press']): q for q in (json.loads(l) for l in (d / 'queues.jsonl').read_text().splitlines() if l)}
    qa, qb = load(a), load(b)
    name = lambda i: (f"{lib[i][2]} – {lib[i][1]}" if i in lib else i)
    md = [f'# Stand diff: {args.a} vs {args.b}', '', (a / 'metrics.md').read_text(), (b / 'metrics.md').read_text(), '## Queues that changed', '']
    changed = 0
    for key in sorted(set(qa) & set(qb)):
        ia = [p['id'] for p in qa[key]['picks']]; ib = [p['id'] for p in qb[key]['picks']]
        if ia == ib: continue
        changed += 1
        md += [f'### {name(key[0])} · {key[1]} · press {key[2]} (same {sum(x == y for x, y in zip(ia, ib))}/{len(ia)})', '',
               '| # | ' + args.a + ' | ' + args.b + ' |', '|---|---|---|']
        md += [f'| {i + 1} | {name(x)} | {name(y)} |' for i, (x, y) in enumerate(zip(ia, ib))]
        md.append('')
    md.insert(2, f'{changed} of {len(set(qa) & set(qb))} queues differ.')
    out = STAND / f'diff-{args.a}-vs-{args.b}.md'
    out.write_text('\n'.join(md) + '\n', encoding='utf-8')
    print(f'{changed} queues differ -> {out}')


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='cmd', required=True)
    r = sub.add_parser('run'); r.add_argument('--state'); r.add_argument('--build-id')
    r.add_argument('--engine', choices=['ranker', 'chain'], default='chain',
                   help='chain runs the current SMART engine. ranker requires the legacy assets')
    r.add_argument('--as2', action='store_true', help="preview artist_sets.py's as2 rules (off in the shipped build)")
    r.add_argument('--no-playlists', action='store_true', help="leave the copy's playlists out of FULL plans (fast 3.3 off)")
    r.add_argument('--seeds', type=int, help='only the first N fixed seeds (a spot check)')
    r.add_argument('--variety', type=float, help='the artist-variety multiplier on the ranker (default 1 = tuned)')
    d = sub.add_parser('diff'); d.add_argument('a'); d.add_argument('b')
    rr = sub.add_parser('rereport'); rr.add_argument('build')
    sb = sub.add_parser('scoreboard'); sb.add_argument('--add', nargs=2, metavar=('LABEL', 'RUN'))
    f = sub.add_parser('fidelity'); f.add_argument('--state')
    f.add_argument('--since', type=int, default=0, help='only presses at or after this epoch ms (the build install time: '
                   'earlier builds may share the model name)')
    a = ap.parse_args()
    {'run': run, 'diff': diff, 'fidelity': fidelity, 'rereport': rereport, 'scoreboard': scoreboard}[a.cmd](a)


if __name__ == '__main__':
    main()
