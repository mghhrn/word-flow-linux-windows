#!/usr/bin/env python3
"""Writes crates/core/src/catalogue.json from the pinned Hugging Face revision.

Run: python3 -I scripts/generate-catalogue.py          (sizes and hashes only)
     python3 -I scripts/generate-catalogue.py --check  (also reads each pack's header to confirm its codes)
"""
import json, pathlib, re, sys, urllib.request, zlib
from concurrent.futures import ThreadPoolExecutor

REPO = "TelegramMessenger/TinyASR"
REVISION = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239"
OUT = pathlib.Path(__file__).resolve().parent.parent / "crates/core/src/catalogue.json"

# pack: [(code, English name, native name)]
PACKS = {
    "en-ru-uk": [("en", "English", "English"), ("ru", "Russian", "Русский"), ("uk", "Ukrainian", "Українська")],
    "en-es-it-pt": [("es", "Spanish", "Español"), ("it", "Italian", "Italiano"), ("pt", "Portuguese", "Português")],
    "fr-de": [("fr", "French", "Français"), ("de", "German", "Deutsch")],
    "nl-sv-no-da-is-af": [
        ("nl", "Dutch", "Nederlands"), ("sv", "Swedish", "Svenska"),
        ("no-Bokmål", "Norwegian (Bokmål)", "Norsk bokmål"), ("no-Nynorsk", "Norwegian (Nynorsk)", "Norsk nynorsk"),
        ("da", "Danish", "Dansk"), ("is", "Icelandic", "Íslenska"), ("af", "Afrikaans", "Afrikaans")],
    "pl-cs-sk": [("pl", "Polish", "Polski"), ("cs", "Czech", "Čeština"), ("sk", "Slovak", "Slovenčina")],
    "bg-sr-hr-bs-sl-mk": [
        ("bg", "Bulgarian", "Български"), ("sr", "Serbian (Cyrillic)", "Српски"),
        ("sr_latn", "Serbian (Latin)", "Srpski"), ("hr", "Croatian", "Hrvatski"), ("bs", "Bosnian", "Bosanski"),
        ("sl", "Slovenian", "Slovenščina"), ("mk", "Macedonian", "Македонски")],
    "hu-fi-et": [("hu", "Hungarian", "Magyar"), ("fi", "Finnish", "Suomi"), ("et", "Estonian", "Eesti")],
    "ro-sq": [("ro", "Romanian", "Română"), ("sq", "Albanian", "Shqip")],
    "lt-lv": [("lt", "Lithuanian", "Lietuvių"), ("lv", "Latvian", "Latviešu")],
    "el": [("el", "Greek", "Ελληνικά")],
    "be": [("be", "Belarusian", "Беларуская")],
    "tr-az": [("tr", "Turkish", "Türkçe"), ("az", "Azerbaijani", "Azərbaycanca")],
    "ar": [
        ("ar", "Arabic", "العربية"), ("ar-EG", "Arabic (Egypt)", "العربية (مصر)"),
        ("ar-Levantine", "Arabic (Levant)", "العربية (الشام)"), ("ar-Gulf", "Arabic (Gulf)", "العربية (الخليج)"),
        ("ar-IQ", "Arabic (Iraq)", "العربية (العراق)"), ("ar-MA", "Arabic (Morocco)", "العربية (المغرب)"),
        ("ar-DZ", "Arabic (Algeria)", "العربية (الجزائر)"), ("ar-TN", "Arabic (Tunisia)", "العربية (تونس)"),
        ("ar-LY", "Arabic (Libya)", "العربية (ليبيا)"), ("ar-SD", "Arabic (Sudan)", "العربية (السودان)"),
        ("ar-YE", "Arabic (Yemen)", "العربية (اليمن)"), ("ar-MR", "Arabic (Mauritania)", "العربية (موريتانيا)")],
    "fa": [("fa", "Persian", "فارسی")],
    "he": [("he", "Hebrew", "עברית")],
    "ku": [("ku-Kurmanji", "Kurdish (Kurmanji)", "Kurmancî"), ("ku-Sorani", "Kurdish (Sorani)", "سۆرانی")],
    "ka-hy": [("ka", "Georgian", "ქართული"), ("hy", "Armenian", "Հայերեն")],
    "kk-ky": [("kk", "Kazakh", "Қазақша"), ("ky", "Kyrgyz", "Кыргызча")],
    "uz": [
        ("uz-Latn", "Uzbek (Latin)", "Oʻzbekcha"), ("uz-Latin-Russian", "Uzbek (Latin, mixed with Russian)", "Oʻzbekcha–ruscha"),
        ("uz-Cyrl", "Uzbek (Cyrillic)", "Ўзбекча")],
    "tt-ba": [("tt", "Tatar", "Татарча"), ("ba", "Bashkir", "Башҡортса")],
    "tg": [("tg", "Tajik", "Тоҷикӣ")],
    "tk": [("tk", "Turkmen", "Türkmençe")],
    "mn": [("mn", "Mongolian", "Монгол")],
    "hi-mr-ur": [
        ("hi", "Hindi", "हिन्दी"), ("hi-Deva", "Hindi (Devanagari only)", "हिन्दी (देवनागरी)"),
        ("mr", "Marathi", "मराठी"), ("mr-Deva", "Marathi (Devanagari only)", "मराठी (देवनागरी)"), ("ur", "Urdu", "اردو")],
    "bn": [("bn", "Bengali", "বাংলা")],
    "gu-bn-pa-si-or-as": [
        ("gu", "Gujarati", "ગુજરાતી"), ("pa", "Punjabi", "ਪੰਜਾਬੀ"), ("si", "Sinhala", "සිංහල"),
        ("or", "Odia", "ଓଡ଼ିଆ"), ("as", "Assamese", "অসমীয়া")],
    "ta-te-kn-ml": [("ta", "Tamil", "தமிழ்"), ("te", "Telugu", "తెలుగు"), ("kn", "Kannada", "ಕನ್ನಡ"), ("ml", "Malayalam", "മലയാളം")],
    "zh": [("zh-Hans", "Chinese (Simplified)", "简体中文"), ("zh-Hant", "Chinese (Traditional)", "繁體中文")],
    "yue": [("yue", "Cantonese", "粵語")],
    "ja": [("ja", "Japanese", "日本語"), ("ja-Hira", "Japanese (Hiragana)", "ひらがな"), ("ja-Kana", "Japanese (Katakana)", "カタカナ")],
    "ko": [("ko", "Korean", "한국어")],
    "vi": [("vi", "Vietnamese", "Tiếng Việt")],
    "th-lo": [("th", "Thai", "ไทย"), ("lo", "Lao", "ລາວ")],
    "my": [("my", "Burmese", "မြန်မာ")],
    "en-km": [("km", "Khmer", "ខ្មែរ")],
    "id-ms": [("id", "Indonesian", "Bahasa Indonesia"), ("ms", "Malay", "Bahasa Melayu")],
    "am": [("am", "Amharic", "አማርኛ")],
}


def get(url, headers={}):
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as r:
        return r.read()


def header_codes(pack):
    """The language codes named in the first bytes of a pack ("lang.K.code" settings)."""
    raw = get(f"https://huggingface.co/{REPO}/resolve/{REVISION}/models/{pack}.tzf.gz", {"Range": "bytes=0-262143"})
    return zlib.decompressobj(31).decompress(raw)


def main():
    listing = json.loads(get(f"https://huggingface.co/api/models/{REPO}/tree/{REVISION}/models"))
    files = {f["path"].removeprefix("models/"): f for f in listing}
    packs = []
    for pack, languages in PACKS.items():
        f = files[f"{pack}.tzf.gz"]
        packs.append({
            "id": pack, "size": f["size"], "sha256": f["lfs"]["oid"],
            "languages": [{"code": c, "name": n, "nativeName": v} for c, n, v in languages],
        })
    codes = [l["code"] for p in packs for l in p["languages"]]
    assert len(codes) == len(set(codes)), "duplicate language code"
    leftover = set(files) - {f"{p}.tzf.gz" for p in PACKS} - {"silero_vad.onnx.gz", "tinylid.bin.gz", "tinypar.tpar.gz", "en-fa.tzf.gz"}
    assert not leftover, f"packs missing from the catalogue: {leftover}"

    if "--check" in sys.argv:
        with ThreadPoolExecutor(8) as pool:
            for p, head in zip(packs, pool.map(header_codes, [p["id"] for p in packs])):
                for l in p["languages"]:
                    # settings are length-prefixed strings, so the code follows its own 32-bit length
                    code = l["code"].encode()
                    if len(code).to_bytes(4, "little") + code not in head and len(code).to_bytes(2, "little") + code not in head:
                        print(f"not found in {p['id']}: {l['code']}")

    OUT.write_text(json.dumps({"revision": REVISION, "packs": packs}, ensure_ascii=False, indent=1) + "\n")
    print(f"{len(packs)} packs, {len(codes)} languages")


main()
