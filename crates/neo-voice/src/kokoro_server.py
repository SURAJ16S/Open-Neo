# Neo's Kokoro voice: a long-lived helper process that turns text into speech.
#
# Same engine and settings as WhiteRabbit's kokoro_tts.py / voice_fx.py: Kokoro v1.0 (ONNX, CPU),
# British voices (b*) use en-gb, and the "jarvis" effects chain (high-pass, 3.5 kHz presence,
# gentle compressor, small room reverb, limiter) from pedalboard.
#
# Protocol (stdin/stdout, one line each): base64(UTF-8 text) in; "OK " + base64(rate as u32 LE +
# 16-bit LE mono PCM) or "ERR " + base64(message) out. "READY" once loaded.
# Settings come from env: NEO_KOKORO_DIR, NEO_KOKORO_VOICE, NEO_KOKORO_SPEED, NEO_KOKORO_FX.
import base64
import os
import random
import sys

proto = sys.stdout
sys.stdout = sys.stderr  # libraries must never write into the protocol stream


def send(tag, payload):
    proto.write(tag + " " + base64.b64encode(payload).decode("ascii") + "\n")
    proto.flush()


def fx_chain(preset):
    if preset in ("", "off"):
        return None
    from pedalboard import (Compressor, HighpassFilter, HighShelfFilter, Limiter,
                            LowShelfFilter, Pedalboard, PeakFilter, Reverb)
    if preset == "clear":
        return Pedalboard([HighpassFilter(cutoff_frequency_hz=110),
                           PeakFilter(cutoff_frequency_hz=3000, gain_db=3.5, q=0.8),
                           Compressor(threshold_db=-18, ratio=3.0, attack_ms=5, release_ms=100),
                           Limiter(threshold_db=-1.0)])
    if preset == "warm":
        return Pedalboard([LowShelfFilter(cutoff_frequency_hz=200, gain_db=2.5),
                           HighShelfFilter(cutoff_frequency_hz=6000, gain_db=-3.0),
                           Compressor(threshold_db=-20, ratio=2.0, attack_ms=10, release_ms=150),
                           Limiter(threshold_db=-1.0)])
    # "jarvis" (default)
    return Pedalboard([HighpassFilter(cutoff_frequency_hz=90),
                       PeakFilter(cutoff_frequency_hz=3500, gain_db=2.5, q=0.9),
                       Compressor(threshold_db=-20, ratio=2.5, attack_ms=8, release_ms=120),
                       Reverb(room_size=0.12, damping=0.6, wet_level=0.07, dry_level=0.93, width=0.6),
                       Limiter(threshold_db=-1.0)])


try:
    import numpy as np
    from kokoro_onnx import Kokoro

    d = os.environ["NEO_KOKORO_DIR"]
    voice = os.environ.get("NEO_KOKORO_VOICE", "bm_fable")
    speed = float(os.environ.get("NEO_KOKORO_SPEED", "1.0"))
    lang = "en-gb" if voice[:1] == "b" else "en-us"
    kokoro = Kokoro(os.path.join(d, "kokoro-v1.0.onnx"), os.path.join(d, "voices-v1.0.bin"))
    if voice not in set(kokoro.get_voices()):
        raise ValueError("Kokoro voice '%s' not found" % voice)
    board = fx_chain(os.environ.get("NEO_KOKORO_FX", "jarvis"))
    kokoro.create("Ready.", voice=voice, speed=speed, lang=lang)  # warm-up: first real line is fast
except Exception as e:  # report instead of READY so Neo can fall back to another voice
    proto.write("FAIL " + str(e).replace("\n", " ") + "\n")
    proto.flush()
    sys.exit(1)

proto.write("READY\n")
proto.flush()
for line in sys.stdin:
    try:
        text = base64.b64decode(line.strip()).decode("utf-8")
        # People don't read every line at one speed: short replies come out brisk, long ones a
        # touch slower, and a little random drift keeps repeated lines from sounding identical.
        words = len(text.split())
        pace = 1.07 if words <= 3 else (0.97 if words >= 18 else 1.0)
        pace *= 1.0 + (random.random() - 0.5) * 0.05
        samples, rate = kokoro.create(text, voice=voice, speed=max(0.5, min(2.0, speed * pace)), lang=lang)
        samples = np.asarray(samples, dtype=np.float32)
        if board is not None:
            # 150 ms of silence lets the reverb tail ring out instead of being cut off.
            padded = np.concatenate([samples, np.zeros(int(rate * 0.15), np.float32)])
            samples = board(padded[np.newaxis, :], rate, reset=True)[0]
        pcm = (np.clip(samples, -1.0, 1.0) * 32767.0).astype("<i2").tobytes()
        send("OK", int(rate).to_bytes(4, "little") + pcm)
    except Exception as e:
        send("ERR", str(e).encode("utf-8"))
