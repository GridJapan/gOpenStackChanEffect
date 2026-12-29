#!/usr/bin/env python3
"""本体に入れる / 元のファームに戻す。
  本体.py 入れる  … 使っていない側の区画に表示プログラムを入れ、起動先だけ切り替える。公式ファームは消さない
  本体.py 戻す    … 控えから、起動先と使った区画を元に戻す
"""
import sys, os, glob, struct, subprocess, tempfile, zlib
HERE = os.path.dirname(os.path.abspath(__file__))
BACK = os.path.join(HERE, '..', '控え', 'flash_16MB.bin')
ELF = os.path.join(HERE, 'target/xtensa-esp32s3-none-elf/release/stackchan-device')
TOOL = (sys.argv[2:] or ['uvx', 'esptool'])

def plan(d):
    """控えから (いま起動している区画番号, 反対側の区画の場所と大きさ, seq) を求める"""
    parts = {}
    for i in range(0x8000, 0x8C00, 32):
        m, t, s, o, l, n, f = struct.unpack('<HBBII16sI', d[i:i+32])
        if m != 0x50AA: break
        parts[n.rstrip(b'\0').decode()] = (o, l)
    ota = parts['otadata'][0]
    seqs = []
    for k in (0, 1):
        e = d[ota+k*0x1000:][:32]
        seq, crc = struct.unpack('<I', e[:4])[0], struct.unpack('<I', e[28:])[0]
        ok = seq != 0xFFFFFFFF and crc == zlib.crc32(e[:4], 0xFFFFFFFF)
        seqs.append(seq if ok else 0)
    seq = max(seqs)
    now = (seq - 1) % 2 if seq else 0
    return parts, ota, now, seq, seqs

def main():
    d = open(BACK, 'rb').read()
    assert len(d) == 0x1000000
    parts, ota, now, seq, seqs = plan(d)
    off, size = parts['ota_%d' % (1 - now)]
    print('区画', {k: (hex(a), hex(b)) for k, (a, b) in parts.items()})
    print('起動中 ota_%d、使う側 ota_%d @ %#x、seq %s' % (now, 1 - now, off, seqs))
    if sys.argv[1] == '見る': return
    port = glob.glob('/dev/cu.usbmodem*')
    if not port: sys.exit('本体が見つかりません')
    run = lambda *a: subprocess.run([*TOOL, '--port', port[0], '--chip', 'esp32s3', *a], check=True)
    with tempfile.TemporaryDirectory() as t:
        img, od = t + '/app.bin', t + '/ota.bin'
        subprocess.run([*TOOL, '--chip', 'esp32s3', 'elf2image', '--flash-mode', 'dio', '--flash-freq', '80m',
                        '--flash-size', '16MB', '-o', img, ELF], check=True, stdout=subprocess.DEVNULL)
        n = (os.path.getsize(img) + 0xFFFF) // 0x10000 * 0x10000
        assert n <= size
        if sys.argv[1] == '入れる':
            new = seq + 1 if seq else 2
            if (new - 1) % 2 != 1 - now: new += 1
            e = struct.pack('<I', new) + b'\xff' * 24
            e += struct.pack('<I', zlib.crc32(e[:4], 0xFFFFFFFF))
            k = seqs.index(min(seqs))  # 古いほうを書き換え、今の記録は残す
            b = bytearray(d[ota:ota+0x2000])
            b[k*0x1000:(k+1)*0x1000] = e.ljust(0x1000, b'\xff')
            open(od, 'wb').write(b)
            run('write-flash', hex(off), img, hex(ota), od)
        elif sys.argv[1] == '戻す':
            open(od, 'wb').write(d[ota:ota+0x2000])
            open(img, 'wb').write(d[off:off+n])
            run('write-flash', hex(off), img, hex(ota), od)

main()
