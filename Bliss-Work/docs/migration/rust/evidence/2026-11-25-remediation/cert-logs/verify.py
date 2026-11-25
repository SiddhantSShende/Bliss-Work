#!/usr/bin/env python3 -I
"""Static verification of the certification artifacts. Reads binaries as data; executes nothing from them."""
import hashlib, json, os, re, subprocess, sys

ART = '/home/blisswork/work/cert-artifacts'
SRC = '/home/blisswork/work/rust-migration-wc/Bliss-Work/rust-services'
OUT = sys.argv[1]

SERVICES = {
    'auth-svc': ['auth-svc'], 'billing-svc': ['billing-svc'], 'doc-converter': ['doc-converter'],
    'email-worker': ['email-worker'], 'integrations-svc': ['integrations-svc'],
    'messaging-svc': ['messaging-svc', 'prune-event-tables', 'gc-attachments', 'redrive-dead-letters', 'backfill-threads'],
    'notification-svc': ['notification-svc'], 'sticky-relay': ['sticky-relay'], 'sticky-svc': ['sticky-svc'],
    'task-svc': ['task-svc'], 'telemetry-svc': ['telemetry-svc'],
    'ws-gateway': ['ws-gateway', 'delivery-svc', 'outbox-redrive'],
}
# Runtime image = debian:trixie-slim + ca-certificates + libsasl2-2 (doc-converter: libreoffice base).
BASE = {'libc.so.6', 'libm.so.6', 'libgcc_s.so.1', 'libdl.so.2', 'libpthread.so.0', 'librt.so.1', 'ld-linux-x86-64.so.2'}
SASL = {'libsasl2.so.2'}
SLIM_MAYBE = {'libz.so.1', 'libstdc++.so.6', 'libzstd.so.1', 'libssl.so.3', 'libcrypto.so.3'}  # present in trixie-slim only as dependencies of other packages: UNVERIFIED without the image
TRIXIE_GLIBC = (2, 41)

def sh(*a):
    return subprocess.run(a, capture_output=True, text=True, check=False).stdout

def info(path):
    d = {'path': path, 'exists': os.path.isfile(path)}
    if not d['exists']:
        return d
    st = os.stat(path)
    d['size'] = st.st_size
    d['exec_bit'] = bool(st.st_mode & 0o111)
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        head = f.read(20)
        f.seek(0)
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    d['sha256'] = h.hexdigest()
    d['elf'] = head[:4] == b'\x7fELF'
    d['elf64'] = d['elf'] and head[4] == 2
    d['machine_x86_64'] = d['elf'] and int.from_bytes(head[18:20], 'little') == 62
    dyn = sh('readelf', '-d', '-W', path)
    d['needed'] = sorted(re.findall(r'Shared library: \[([^\]]+)\]', dyn))
    syms = sh('readelf', '--dyn-syms', '-W', path)
    vers = {tuple(int(x) for x in m.split('.')) for m in re.findall(r'GLIBC_(\d+(?:\.\d+)+)', syms)}
    d['max_glibc'] = '.'.join(map(str, max(vers))) if vers else None
    d['glibc_ok_for_trixie'] = (max(vers) <= TRIXIE_GLIBC) if vers else True
    d['stripped'] = 'no symbols' in sh('file', '-b', path) or 'stripped' in sh('file', '-b', path)
    return d

def classify(needed, svc):
    unprovided, unverified = [], []
    for lib in needed:
        if lib in BASE or lib in SASL:
            continue
        (unverified if lib in SLIM_MAYBE else unprovided).append(lib)
    return unprovided, unverified

def dockerfile_refs(svc):
    text = open(f'{SRC}/{svc}/Dockerfile').read()
    installs = re.findall(r'install -D target/release/(\S+) /out/(\S+)', text)
    copies = re.findall(r'COPY[^\n]*--from=build /out/(\S+) (/app/\S+)', text)
    return installs, copies

def strings_has(path, needle):
    out = subprocess.run(['strings', '-a', path], capture_output=True, text=True).stdout
    return needle in out

result = {'services': {}, 'checks': []}
for svc, bins in SERVICES.items():
    s = {'binaries': {}, 'docker_installs': [], 'docker_copies': [], 'docker_problems': []}
    for b in bins:
        s['binaries'][b] = info(f'{ART}/{svc}/{b}')
    installs, copies = dockerfile_refs(svc)
    s['docker_installs'], s['docker_copies'] = installs, copies
    built = {b for b in bins if s['binaries'][b]['exists']}
    for src, dst in installs:
        if src not in built:
            s['docker_problems'].append(f'Dockerfile installs target/release/{src} but no such artifact was built')
    installed = {dst for _, dst in installs}
    for out_name, app_path in copies:
        if out_name not in installed:
            s['docker_problems'].append(f'Dockerfile copies /out/{out_name} which no `install -D` produces')
    # every binary this package builds that the image ships must be referenced
    shipped = {n for n, _ in copies}
    for b in bins:
        if b not in shipped and b != svc:
            s['docker_problems'].append(f'binary {b} is built but not copied into the image')
    result['services'][svc] = s

# email-worker SMTP verification
EW = 'email-worker'
REFUSAL = 'refusing to start rather than drop mail'
ew = {}
for label, path in [('default', f'{ART}/{EW}/{EW}'), ('no-default-features', f'{ART}/email-worker-no-default-features/{EW}.nosmtp'),
                    ('all-features', f'{ART}/email-worker-all-features/{EW}'), ('dockerfile-command', f'{ART}/email-worker-dockerfile-cmd/{EW}.dockerfile')]:
    if os.path.isfile(path):
        ew[label] = {'sha256': hashlib.sha256(open(path, 'rb').read()).hexdigest(), 'size': os.path.getsize(path),
                     'has_refusal_string': strings_has(path, REFUSAL),
                     'has_lettre_paths': strings_has(path, 'lettre-0.11'),
                     'has_smtp_starttls_code': strings_has(path, 'STARTTLS')}
result['email_worker_smtp'] = ew
json.dump(result, open(OUT, 'w'), indent=1)
print('wrote', OUT)
