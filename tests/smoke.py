"""Black-box tests. Work only on disposable copies of the examples."""
from pathlib import Path
import subprocess, shutil, tempfile, os, time, sys
ROOT=Path(__file__).resolve().parents[1]
CLI=Path(sys.argv[sys.argv.index('--anvix')+1]).resolve() if '--anvix' in sys.argv else ROOT/'target/release/anvix'
def clone(name):
    return shutil.copytree(ROOT/'examples'/name,tmp/name,ignore=shutil.ignore_patterns('.anvix','target','bin','obj'))
def edit(name,a,b):
    path=proj/name
    text=path.read_text()
    assert a in text
    path.write_text(text.replace(a,b))
def check(label,want,avoid=(),error=False):
    start=time.perf_counter()
    # This suite edits the legacy TypeScript entry and checks its diagnostics.
    p=subprocess.run([CLI,'run',proj],env={**os.environ, 'ANVIX_FRONTEND':'ts'},stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True,timeout=180)
    ms=round((time.perf_counter()-start)*1000)
    if bool(p.returncode)!=error or any(w not in p.stdout for w in want) or any(w in p.stdout for w in avoid):
        raise AssertionError(label+'\n'+p.stdout)
    print(f'PASS {ms:5} ms  {label}',flush=True)
    for line in p.stdout.splitlines():
        if line.startswith(('Frame','C#','build.ts(')):print('  '+line)
with tempfile.TemporaryDirectory() as work:
    tmp=Path(work)
    proj=tmp/'plain'
    subprocess.run(['cargo','new','--quiet','--vcs','none',proj],check=True)
    init=[CLI,'init',proj]
    subprocess.run(init,check=True)
    check('existing Cargo package',['Hello, world!'])
    before=(proj/'build.ts').read_bytes()
    assert subprocess.run(init,capture_output=True).returncode and before==(proj/'build.ts').read_bytes()
    print("PASS           init refuses to overwrite")
    proj=clone('player')
    check('video: clean',['RUN  ffmpeg','Frame 2','BUILT  '])
    check('video: unchanged',['HIT  ffmpeg','HIT  native/frame.cpp','HIT  tsrs','Frame 2'],['RUN  ','BUILT  '])
    edit('overlay.ts','brightness','mean')
    check('TS overlay change',['RUN  overlay.js','mean ','HIT  ffmpeg','HIT  native/frame.cpp','HIT  tsrs'])
    edit('rules/video.ts','scale=32:32','scale=32:32:flags=neighbor')
    check('shared TS changes filter',['RUN  tsrs','RUN  ffmpeg','HIT  overlay.js','Frame 2'])
    edit('build.ts','bin: "player"','bin: 42')
    check('invalid TS stops build',['TS2322'],['CARGO','Frame 0','RUN  ffmpeg'],True)
    edit('build.ts','bin: 42','bin: "player"')
    check('valid plan restored',['Frame 2','HIT  tsrs'])
    for f in (proj/'.anvix').rglob('preview.gray'):f.write_bytes(b'corruption')
    check('corrupt output repaired',['RUN  ffmpeg','Frame 2'])
    if '--vulkan' in sys.argv:
        edit('rules/video.ts','placebo = false','placebo = true')
        check('FFmpeg + libplacebo via Vulkan',['RUN  ffmpeg','Frame 2'])
    if '--score' in sys.argv:
        proj=clone('score')
        check('score: clean',['RUN  dotnet','score = 14'])
        check('score: unchanged',['score = 14','HIT  dotnet'],['RUN  ','BUILT  '])
        edit('native/weights.h','1, 2, 3','2, 2, 3')
        check('header change relinks Rust',['RUN  native/score.cpp','HIT  dotnet','score = 15','BUILT  '])
        edit('client/Program.cs','1 2 3','2 2 3')
        check('C# edit',['RUN  dotnet','HIT  native/score.cpp','score = 17'])
        edit('src/main.rs','predict(x.as_ptr())','predict(x.as_ptr()) + 2.0')
        check('Rust edit',['HIT  dotnet','HIT  native/score.cpp','score = 19'],['RUN  '])
