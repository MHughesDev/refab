"""Build Refab's architecture page: the template with the data, the outline and the plan set into it.

Run from this folder: python3 build.py [output file]. It fails, listing every problem, when the data is not true to itself
or to the documents it cites."""
import json, os, re, sys

data = json.load(open('arch.json', encoding='utf-8'))
outline = json.load(open('outline.json', encoding='utf-8'))
nodes = data['nodes']
bad = []
KINDS = {'path', 'gate', 'use', 'store'}
STATES = {'b', 'p', 't', 'x'}
here = os.path.dirname(os.path.abspath(__file__))
docs = os.path.normpath(os.path.join(here, '..', '..'))
for nid, n in nodes.items():
    for key in ('name', 'state', 'text'):
        if not n.get(key):
            bad.append(f'{nid}: has no {key}')
    if n.get('state') and n['state'] not in STATES:
        bad.append(f'{nid}: state {n["state"]} is not one of {sorted(STATES)}')


def parts_of(node):
    return [i for r in node.get('rows', []) for c in r['cols'] for i in c['ids']]


# 1. Every part a view names exists; an arrow and a step name only parts of their own view.
for nid, n in nodes.items():
    if not re.fullmatch(r'[a-z0-9][a-z0-9-]*', nid):
        bad.append('id not plain: ' + nid)
    ids = parts_of(n)
    for i in ids:
        if i not in nodes:
            bad.append(f'{nid}: unknown part {i}')
    for e in n.get('edges', []):
        for i in e[:2]:
            if i not in ids:
                bad.append(f'{nid}: edge names {i}, not in this view')
    # The graph view draws every arrow as a link between two parts, and lights a step's arrows by their ends.
    pairs = set()
    for e in n.get('edges', []):
        if len(e) < 2 or e[0] not in nodes or e[1] not in nodes or e[0] == e[1]:
            bad.append(f'{nid}: arrow {e[:2]} does not join two different existing parts')
        elif len(e) < 3 or not isinstance(e[2], str) or not e[2].strip():
            bad.append(f'{nid}: arrow {e[:2]} does not say what it carries')
        elif len(e) > 3 and isinstance(e[3], str) and e[3] not in KINDS:
            bad.append(f'{nid}: arrow {e[:2]} has kind {e[3]}, not one of {sorted(KINDS)}')
        pairs.add((e[0], e[1]) if len(e) >= 2 else None)
    for s in n.get('steps', []) + [x for w in n.get('walks', []) for x in w['steps']]:
        for i in s.get('at', []):
            if i not in ids:
                bad.append(f'{nid}: step names {i}, not in this view')
        for e in s.get('edges', []):
            if (e[0], e[1]) not in pairs and (e[1], e[0]) not in pairs:
                bad.append(f'{nid}: a step lights {e[0]} to {e[1]}, which is no arrow of this view')

# 1b. Where an arrow lands. An arrow whose end is a module with inner parts says, in an object at the end of the
#     arrow, which inner part it reaches: {"module": "inner part"} or {"module": ["inner part", ...]}, and on down
#     for an inner part that has parts of its own, in both directions (into the target, out of the source). The page
#     re-points the arrow to the deepest opened part it reaches. An end whose inner part the evidence cannot name is
#     listed in `landsUnknown` with its reason, and the arrow stays on the module's edge.
unknown = set()
for u in data.get('landsUnknown', []):
    if not u.get('why'):
        bad.append(f'landsUnknown: {u} gives no reason')
    unknown.add((u.get('view'), u.get('from'), u.get('to'), u.get('at')))
landed = notknown = 0
for nid, n in nodes.items():
    for e in n.get('edges', []):
        lands = e[-1] if e and isinstance(e[-1], dict) else {}
        reached, todo = set(), [i for i in e[:2] if i in nodes]
        while todo:
            m = todo.pop()
            if not nodes[m].get('rows'):
                continue
            if m not in lands:
                if (nid, e[0], e[1], m) in unknown:
                    notknown += 1
                else:
                    bad.append(f'{nid}: arrow {e[0]} to {e[1]} meets {m}, which has inner parts, and says neither where it lands nor that this is not known')
                continue
            reached.add(m)
            to = lands[m] if isinstance(lands[m], list) else [lands[m]]
            if not to or len(set(to)) != len(to):
                bad.append(f'{nid}: arrow {e[0]} to {e[1]} lands in {m} on an empty or repeated list')
            for t in to:
                if t not in parts_of(nodes[m]):
                    bad.append(f'{nid}: arrow {e[0]} to {e[1]} lands on {t}, which is not an inner part of {m}')
                else:
                    todo.append(t)
            landed += 1
        for m in sorted(set(lands) - reached):
            bad.append(f'{nid}: arrow {e[0]} to {e[1]} names {m} in lands, which neither of its ends reaches')
for v, a, b, m in sorted(unknown, key=str):
    if not any(e[0] == a and e[1] == b for e in nodes.get(v, {}).get('edges', [])):
        bad.append(f'landsUnknown: {v} has no arrow {a} to {b}')

# 2. The outline: the first screen's stations and shelves. Every part of the root view is in
#    exactly one of them, so the short first screen leaves nothing out and shows nothing twice.
RESERVED = {'settings', 'sidebar', 'customize', 'upgrade', 'downloads', 'overview'}
placed = []
for kind in ('stations', 'shelves'):
    for st in outline[kind]:
        sid = st['id']
        if not re.fullmatch(r'[a-z][a-z0-9-]*', sid) or sid in nodes or sid in RESERVED or sid.startswith('comment-'):
            bad.append(f'outline: {sid} is not a free plain name')
        for key in ('name', 'short', 'text'):
            if not st.get(key):
                bad.append(f'outline: {sid} has no {key}')
        for g in st['groups']:
            for i in g['ids']:
                if i not in nodes:
                    bad.append(f'outline: {sid} names unknown part {i}')
                placed.append(i)
root_parts = parts_of(nodes[data['root']])
for i in sorted(set(root_parts) - set(placed)):
    bad.append(f'outline: {i} is in the root view and in no station or shelf')
for i in sorted(set(placed) - set(root_parts)):
    bad.append(f'outline: {i} is in a station or shelf and not in the root view')
for i in sorted({i for i in placed if placed.count(i) > 1}):
    bad.append(f'outline: {i} is placed twice')
if len(outline['stations']) > 6:
    bad.append('outline: more than six stations; the first screen is meant to be short')

# 3. Every part can be reached by opening parts from the first screen.
seen, todo = set(), list(placed)
while todo:
    i = todo.pop()
    if i in seen or i not in nodes:
        continue
    seen.add(i)
    todo.extend(parts_of(nodes[i]))
for i in sorted(set(nodes) - seen - {data['root']}):
    bad.append(f'{i} cannot be reached from the first screen')

# 4. The seam: the outline names the one part that is the boundary between the kernel and the packs. It sits in a
#    station that is followed by another (the packs hang off it), and its view has a row of extension points.
pinned = outline.get('pinned')
if pinned and pinned not in [s['id'] for s in outline.get('shelves', [])]:
    bad.append(f'outline: pinned names {pinned}, which is not a shelf')
seam = outline.get('seam')
if seam:
    holders = [i for i, st in enumerate(outline['stations']) if any(seam in g['ids'] for g in st['groups'])]
    if len(holders) != 1:
        bad.append(f'outline: the seam {seam} is not in exactly one station')
    elif holders[0] + 1 >= len(outline['stations']):
        bad.append(f'outline: the seam {seam} is in the last station, so nothing hangs off it')
    if not any(re.search('extension', r.get('title', ''), re.I) for r in nodes.get(seam, {}).get('rows', [])):
        bad.append(f'outline: the seam {seam} has no row of extension points to draw on it')

# 5. Every decision record a part cites by number exists, so the reading panel can link to it.
decisions = os.path.join(docs, 'decisions')
records = {f[:4]: f for f in os.listdir(decisions) if re.match(r'\d{4}-.*\.md$', f)}
cited = set()
for nid, n in nodes.items():
    for key in ('decided', 'weighing'):
        for line in n.get(key) or []:
            for num in re.findall(r'\b(0\d{3})\b', line):
                if num not in records:
                    bad.append(f'{nid}: cites decision {num}, which has no record')
                cited.add(num)
data['records'] = {k: records[k] for k in sorted(cited) if k in records}


# 5b. Every specification a part cites exists and has the heading it names: "specs/safety-policy.md#Bridge local gate
#     (layer 2)". The page links each one to that heading on GitHub. Every part of the product (not outside it) cites at
#     least one specification or decision record, so a reader can always find where it comes from.
def slug(heading):
    return re.sub(r'\s', '-', re.sub(r'[^\w\s-]', '', heading.strip().lower()))


headings = {}
for nid, n in nodes.items():
    links = []
    for ref in n.get('specs') or []:
        path, _, head = ref.partition('#')
        full = os.path.join(docs, path)
        if not os.path.isfile(full):
            bad.append(f'{nid}: cites {path}, which does not exist under docs/')
            continue
        if path not in headings:
            headings[path] = [re.sub(r'^#+\s*', '', l).strip() for l in open(full, encoding='utf-8') if re.match(r'#+\s', l)]
        if head and head not in headings[path]:
            bad.append(f'{nid}: cites {path} heading "{head}", which it does not have')
            continue
        links.append({'t': os.path.basename(path).removesuffix('.md') + (' › ' + head if head else ''),
                      'u': path + ('#' + slug(head) if head else '')})
    n['specLinks'] = links
    cites_adr = any(re.search(r'\b0\d{3}\b', line) for line in n.get('decided') or [])
    if n.get('state') in ('b', 'p', 't') and not links and not cites_adr:
        bad.append(f'{nid}: is part of the product and cites no specification and no decision record')

# 5c. The work packages (docs/plan/packages.json): a part names the package that builds it, and the package exists.
#     The title bar counts packages done of all.
plan_file = os.path.join(docs, 'plan', 'packages.json')
packages = json.load(open(plan_file, encoding='utf-8'))['packages'] if os.path.isfile(plan_file) else []
pk = {p['id']: p for p in packages}
for p in packages:
    if not os.path.isfile(os.path.join(docs, 'plan', p['file'])):
        bad.append(f'plan: package {p["id"]} names {p["file"]}, which does not exist')
for nid, n in nodes.items():
    if n.get('package') and n['package'] not in pk:
        bad.append(f'{nid}: is built by package {n["package"]}, which docs/plan/packages.json does not have')
    if n.get('package') and n.get('state') == 'x':
        bad.append(f'{nid}: is outside the product but names a package')
data['packages'] = {p['id']: {k: p[k] for k in ('title', 'milestone', 'status', 'file')} for p in packages}

# 6. The page itself: the three panels, the map, the one script and its version, and the title the host expects.
template = open('template.html', encoding='utf-8').read()
for need in ('<title>RefabArchitecture</title>', 'id="left"', 'id="graph"', 'id="right"', 'id="reader"', 'id="tree"',
             'https://cdnjs.cloudflare.com/ajax/libs/d3/7.9.0/d3.min.js', ':root:not([data-theme="light"])', ':root[data-theme="dark"]'):
    if need not in template:
        bad.append(f'template.html: missing {need}')
for src in re.findall(r'<script[^>]+src="([^"]+)"|\.src=\'([^\']+)\'', template):
    url = src[0] or src[1]
    if not re.match(r'https://(cdnjs\.cloudflare\.com|cdn\.jsdelivr\.net/npm|unpkg\.com)/.*\d+\.\d+\.\d+', url):
        bad.append(f'template.html: script {url} is not from an allowed host at an exact version')

if bad:
    print('\n'.join(bad))
    sys.exit(1)

# 7. How much is built: packages done of all in the plan; before there is a plan, parts built of all parts of ours.
if packages:
    done = sum(1 for p in packages if p.get('status') == 'done')
    data['percent'] = 100 * done // len(packages)
    data['progress'] = f'{done} of {len(packages)} packages'
else:
    ours = [n for n in nodes.values() if n.get('state') != 'x']
    built = sum(1 for n in ours if n.get('state') == 'b')
    data['percent'] = 100 * built // max(1, len(ours))
    data['progress'] = f'{built} of {len(ours)} parts built'

data['outline'] = outline
if template.count('/*DATA*/null/*END*/') != 1:
    print('template.html must hold the data marker exactly once')
    sys.exit(1)
page = template.replace('/*DATA*/null/*END*/', json.dumps(data, ensure_ascii=False).replace('</', '<\\/'))
open(sys.argv[1] if len(sys.argv) > 1 else 'RefabArchitecture.html', 'w', encoding='utf-8').write(page)
print('stations:', len(outline['stations']), 'shelves:', len(outline['shelves']),
      'views:', sum(1 for n in nodes.values() if n.get('rows')), 'parts:', len(nodes), 'bytes:', len(page))
print('arrows that land on an inner part:', sum(1 for n in nodes.values() for e in n.get('edges', []) if isinstance(e[-1], dict)),
      'landings:', landed, 'not known:', notknown)
