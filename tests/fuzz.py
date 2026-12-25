import random,glob,subprocess,collections
seeds=[open(f).read() for f in glob.glob('examples/**/*.bn',recursive=True)]+[open('src/prelude.bn').read()]
tok=['(',')','[',']','{','}',':',',','.','=','|>','->','fn ','if ','else','match ','type ','trait ','impl ','import ','requires ','uses ','"','\\','\n','    ','#','..','?','<','>','_0','9999999999999999999','é','×','²','{x:','-']
found={}
random.seed(1)
for i in range(2500):
    s=random.choice(seeds)
    for _ in range(random.randint(1,8)):
        p=random.randrange(len(s)+1); op=random.random()
        if op<.4: s=s[:p]+random.choice(tok)+s[p:]
        elif op<.7: s=s[:p]+s[p+random.randint(1,30):]
        else:
            q=random.randrange(len(s)+1); s=s[:p]+s[q:q+random.randint(1,60)]+s[p:]
    if i%500==0: s=random.choice(['(','[','{','-','not '])*20000
    open('/tmp/fz.bn','w').write(s)
    for cmd in (['check'],['fmt','--check']):
        try:
            r=subprocess.run(['./target/release/bn',*cmd,'/tmp/fz.bn'],capture_output=True,timeout=10); c=r.returncode; e=r.stderr.decode(errors='replace')
        except subprocess.TimeoutExpired: c,e='timeout',''
        if c not in (0,1):
            key=(cmd[0],c,next((l for l in e.split('\n') if 'panicked' in l or 'overflow' in l),'')[:120])
            if key not in found: found[key]=s; open(f'/tmp/crash{len(found)}.bn','w').write(s)
for k in found: print(len(found[k]),k)
print('distinct',len(found))
