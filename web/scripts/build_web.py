#!/usr/bin/env python3
"""Builds the pure static WebUSB + WASM edition into dist/web/."""

from __future__ import annotations

import gzip
import hashlib
import json
import os
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WEB_SRC = ROOT / "web" / "src"
PROFILES_DIR = ROOT / "profiles"
OUT_DIR = ROOT / "dist" / "web"
WASM_TARGET = ROOT / "target" / "wasm32-unknown-unknown" / "release" / "pen_web_wasm.wasm"
SITE_URL = os.environ.get("PEN_WEB_SITE_URL", "https://pentool.codingxiaoheng.me").rstrip("/")
COMPRESSIBLE_SUFFIXES = {
    ".html",
    ".css",
    ".js",
    ".json",
    ".svg",
    ".xml",
    ".txt",
    ".webmanifest",
    ".wasm",
    ".md",
}
COMPRESSIBLE_EXACT_NAMES = {"LICENSE"}


def detect_app_version() -> str:
    try:
        out = subprocess.check_output(
            ["git", "describe", "--tags", "--always"],
            cwd=ROOT,
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
        if out:
            return out.lstrip("v")
    except Exception:
        pass
    return "dev"


def detect_lastmod_date() -> str:
    try:
        out = subprocess.check_output(
            ["git", "log", "-1", "--format=%cs"],
            cwd=ROOT,
            text=True,
            stderr=subprocess.DEVNULL,
        ).strip()
        if out:
            return out
    except Exception:
        pass
    return datetime.now(timezone.utc).date().isoformat()


def write_seo_files(out_dir: Path, app_version: str, lastmod: str) -> None:
    css_path = out_dir / "styles.css"
    index_path = out_dir / "index.html"
    css_hash = sha256_file(css_path)[:8]

    html = index_path.read_text(encoding="utf-8")
    html = html.replace("__APP_VERSION__", app_version)
    html = html.replace('href="./styles.css"', f'href="./styles.css?v={css_hash}"')
    index_path.write_text(html, encoding="utf-8")

    robots_txt = (
        "User-agent: *\n"
        "Allow: /\n"
        "Disallow: /profiles/*.bin\n"
        "Disallow: /profiles/*.itb\n"
        "\n"
        f"Sitemap: {SITE_URL}/sitemap.xml\n"
    )
    (out_dir / "robots.txt").write_text(robots_txt, encoding="utf-8")

    sitemap_xml = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n'
        "  <url>\n"
        f"    <loc>{SITE_URL}/</loc>\n"
        f"    <lastmod>{lastmod}</lastmod>\n"
        "    <changefreq>weekly</changefreq>\n"
        "    <priority>1.0</priority>\n"
        "  </url>\n"
        "</urlset>\n"
    )
    (out_dir / "sitemap.xml").write_text(sitemap_xml, encoding="utf-8")


def generate_gzip_sidecars(out_dir: Path) -> int:
    count = 0
    for path in sorted(out_dir.rglob("*")):
        if not path.is_file() or path.suffix == ".gz":
            continue
        if path.suffix.lower() not in COMPRESSIBLE_SUFFIXES and path.name not in COMPRESSIBLE_EXACT_NAMES:
            continue
        raw = path.read_bytes()
        if len(raw) < 256:
            continue
        compressed = gzip.compress(raw, compresslevel=9)
        if len(compressed) >= len(raw):
            continue
        gz_path = path.with_name(f"{path.name}.gz")
        gz_path.write_bytes(compressed)
        st = path.stat()
        os.utime(gz_path, (st.st_atime, st.st_mtime))
        count += 1
    return count


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while True:
            chunk = f.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def build_wasm(skip_cargo: bool) -> None:
    if skip_cargo and WASM_TARGET.is_file():
        return
    print("[*] Building pen-web-wasm (wasm32-unknown-unknown --release)...")
    subprocess.run(
        ["cargo", "build", "--release", "--target", "wasm32-unknown-unknown", "-p", "pen-web-wasm"],
        cwd=ROOT,
        check=True,
    )
    if not WASM_TARGET.is_file():
        raise FileNotFoundError(f"Expected WASM artifact not found: {WASM_TARGET}")


def resolve_profiles(out_profiles_dir: Path) -> dict:
    raw_map: dict[str, tuple[Path, dict]] = {}
    for entry in sorted(PROFILES_DIR.iterdir()):
        if not entry.is_dir():
            continue
        pjson = entry / "profile.json"
        if not pjson.is_file():
            continue
        data = json.loads(pjson.read_text(encoding="utf-8"))
        raw_map[data["id"]] = (entry, data)

    if not raw_map:
        raise RuntimeError(f"No profiles found under {PROFILES_DIR}")

    copied_assets: dict[str, dict] = {}

    def ensure_asset_copied(src_path: Path, rel_out: str) -> dict:
        if rel_out in copied_assets:
            return copied_assets[rel_out]
        dest = out_profiles_dir / rel_out
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src_path, dest)
        meta = {
            "url": f"./profiles/{rel_out}",
            "size": dest.stat().st_size,
            "sha256": sha256_file(dest),
        }
        copied_assets[rel_out] = meta
        return meta

    resolved_profiles = []
    for pid in sorted(raw_map.keys()):
        pdir, raw = raw_map[pid]
        base_id = raw.get("extends")
        base_dir, base_raw = raw_map[base_id] if base_id and base_id in raw_map else (None, None)

        merged = dict(raw)
        if base_raw:
            for list_key in ("maskrom_pids", "chip_info_tokens"):
                if not merged.get(list_key):
                    merged[list_key] = list(base_raw.get(list_key, []))
            for str_key in ("usb471", "usb472", "rescue_itb"):
                if not merged.get(str_key):
                    merged[str_key] = base_raw.get(str_key)
            if not merged.get("usb_gadget") and base_raw.get("usb_gadget"):
                merged["usb_gadget"] = base_raw["usb_gadget"]

        assets: dict[str, dict] = {}
        for asset_key in ("usb471", "usb472", "rescue_itb"):
            rel_name = merged.get(asset_key)
            if not rel_name:
                continue
            direct = pdir / rel_name
            if direct.is_file():
                rel_out = f"{pdir.name}/{rel_name}"
                assets[asset_key] = ensure_asset_copied(direct, rel_out)
            elif base_dir is not None and (base_dir / rel_name).is_file():
                rel_out = f"{base_dir.name}/{rel_name}"
                assets[asset_key] = ensure_asset_copied(base_dir / rel_name, rel_out)

        merged["assets"] = assets
        resolved_profiles.append(merged)

    return {
        "schema_version": 1,
        "profiles": resolved_profiles,
    }


def main() -> int:
    skip_cargo = "--skip-cargo" in sys.argv[1:]
    build_wasm(skip_cargo=skip_cargo)

    if OUT_DIR.exists():
        shutil.rmtree(OUT_DIR)
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    # Copy static frontend files
    shutil.copytree(WEB_SRC, OUT_DIR, dirs_exist_ok=True)

    # Inject version, cache-bust stylesheet, and emit robots.txt + sitemap.xml
    app_version = detect_app_version()
    lastmod = detect_lastmod_date()
    write_seo_files(OUT_DIR, app_version=app_version, lastmod=lastmod)

    # Bundle root license and third-party binary provenance notices
    for doc_name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        doc_path = ROOT / doc_name
        if not doc_path.is_file():
            raise FileNotFoundError(f"Expected legal notice file not found: {doc_path}")
        shutil.copy2(doc_path, OUT_DIR / doc_name)

    # Copy WASM artifact
    assets_dir = OUT_DIR / "assets"
    assets_dir.mkdir(parents=True, exist_ok=True)
    wasm_dest = assets_dir / "pen_web_wasm.wasm"
    shutil.copy2(WASM_TARGET, wasm_dest)

    # Build deduplicated profiles/ payloads and index.json
    out_profiles = OUT_DIR / "profiles"
    out_profiles.mkdir(parents=True, exist_ok=True)
    index_data = resolve_profiles(out_profiles)
    (out_profiles / "index.json").write_text(
        json.dumps(index_data, ensure_ascii=False, indent=2) + "\n",
        encoding="utf-8",
    )

    gz_count = generate_gzip_sidecars(OUT_DIR)
    total_bytes = sum(p.stat().st_size for p in OUT_DIR.rglob("*") if p.is_file())
    print(f"[OK] Built {OUT_DIR} (v={app_version}, {len(index_data['profiles'])} profiles, WASM={wasm_dest.stat().st_size // 1024} KiB, {gz_count} gz sidecars, total={total_bytes / 1048576:.2f} MiB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
