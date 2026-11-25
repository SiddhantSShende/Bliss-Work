# doc-converter (Rust)

The Office Document Sandbox, ported from `services/doc-converter` (Python). Untrusted DOC/DOCX/XLS/XLSX/PPT/PPTX in; a PDF, a sheets JSON, or a closed error code out. LibreOffice headless does the conversion exactly as before. Full migration report and gate status: [`docs/migration/rust/doc-converter-migration.md`](../../docs/migration/rust/doc-converter-migration.md).

```
POST /convert?kind=<doc|docx|xls|xlsx|ppt|pptx>   body = the raw file, Content-Length required
GET  /healthz     GET /metrics      (anything else: 415 unsupported / 501 for other methods)
doc-converter healthcheck           exit 0 iff /healthz is 200 (the image has no Python/curl)
```

Configuration is the same environment variables as the Python service (`CONVERT_*`, `PORT`); see `src/config.rs`.

## Build and test

```bash
tools/dev/cargo.sh test -p doc-converter                                   # 45 unit + 10 HTTP integration
docker build -f rust-services/doc-converter/Dockerfile -t bliss/doc-converter-rust:dev .   # from the project root
```

## Prove it matches the Python service

All of these use throwaway containers on an internal-only network (never the production stack):

```bash
python3 -I doc-converter/tests/parity/gen_parity_assets.py            # hostile corpus + scenarios + rules
doc-converter/tests/parity/run-parity.sh --image parity-legacy-lo --mode live     # Rust vs live Python, same LibreOffice
doc-converter/tests/parity/run-parity.sh --image dev --mode golden                # production image vs committed goldens
doc-converter/tests/parity/run-parity.sh --control                                # Python vs Python: the harness noise floor
doc-converter/tests/parity/run-python-suite.sh dev                    # the ORIGINAL unmodified Python test suite
doc-converter/tests/security_check.sh                                 # uid, read-only fs, caps, network isolation, OOM
doc-converter/tests/parity/bench.sh > .parity-out/bench.json          # like-for-like performance
```

`tests/data/gen_python_vectors.py` regenerates the CPython differential vectors (run inside the legacy image).

## Deploying / rolling back

`deploy/docker-compose.rust.yml` is an overlay for the existing compose files; it changes only this service (and its healthcheck). Rollback is the same command without the overlay. See the report §17.
