import random,subprocess
bad=0; random.seed(int(__import__('sys').argv[1]) if len(__import__('sys').argv)>1 else 7)
def run(args):
    r=subprocess.run(['./target/release/bn','run',*args,'fuzz_case.bn'],capture_output=True,text=True,timeout=20); return r.returncode,r.stdout,r.stderr
for case in range(350):
    names=['a','b','c','d']
    body=['    a = [1, 2]','    b = a','    c = [n]','    d = xs']
    for _ in range(random.randint(3,14)):
        x,y=random.choice(names),random.choice(names); k=random.randint(0,9); op=random.randrange(16)
        if op==0: body.append(f'    {x} = append({y}, {k})')
        elif op==1: body.append(f'    {x} = {y}')
        elif op==2: body.append(f'    for i in range({k*3})\n        {x} = append({x}, i + {k})')
        elif op==3: body.append(f'    for v in {y}\n        if v > {k}\n            break\n        {x} = append({x}, v)')
        elif op==4: body.append(f'    {x} = [{k}, len({y}), sum({y})]')
        elif op==5: body.append(f'    if len({y}) > {k}\n        {x} = {y}\n    else\n        {x} = append({y}, n)')
        elif op==6: body.append(f'    {x} = id({y})')
        elif op==7: body.append(f'    {x} = twice({y}, {k})')
        elif op==8: body.append(f'    {x} = rec({y}, {k})')
        elif op==9: body.append(f'    {x} = append({y}, len(flo({k})))')
        elif op in (10,11): body.append(f'    if len({x}) > 0\n        {x}[{k} % len({x})] = {k} + len({y}) + sum({x})')
        elif op==12: body.append(f'    for i in range(len({x}))\n        {x}[i] = {x}[i] + i + {k}\n        {y} = {x}\n        if i > 3\n            break')
        elif op==13: body.append(f'    for v in {x}\n        if len({x}) > 0 and v < 100\n            {x}[0] = v + 1\n        {y} = append({y}, v)\n        if len({y}) > 30\n            break')
        elif op==14: body.append(f'    {x} = poke({y}, {k})')
        else: body.append(f'    {x} = order({y})')
    body.append('    [sum(a), len(a), sum(b), len(b), sum(c), len(c), sum(d), len(d)]')
    src='fn poke(xs, k)\n    ys = xs\n    if len(xs) > 0\n        xs[0] = k\n        ys[len(ys) - 1] = k + 1\n        xs = append(xs, sum(ys))\n    xs\n\nfn order(xs)\n    for i in range(len(xs))\n        for j in range(len(xs) - i - 1)\n            if xs[j] > xs[j + 1]\n                t = xs[j]\n                xs[j] = xs[j + 1]\n                xs[j + 1] = t\n    xs\n\nfn id(xs)\n    xs\n\nfn twice(xs, k)\n    append(id(append(xs, k)), k)\n\nfn rec(xs, k)\n    if k <= 0\n        return xs\n    rec(append(xs, k), k - 1)\n\nfn flo(n)\n    out = [0.5]\n    for i in range(n)\n        out = append(out, i / 2)\n    out\n\nfn f(n, xs)\n'+'\n'.join(body)+'\n\nys = [4, 5, 6]\nfor r in range(3)\n    print(f(r, ys), ys)\nz = ys\nfor i in range(3)\n    z[i] = i * 10\nw = z\nfor i in range(3)\n    z[i] = z[i] + 1\nprint(z, w, ys)\n'
    open('fuzz_case.bn','w').write(src)
    a,b=run([]),run(['--no-native'])
    if case%50==0:
        clif=subprocess.run(['./target/release/bn','emit','clif','fuzz_case.bn'],capture_output=True,text=True,timeout=20).stdout
        print(case,'native copies present:' , 'fn0' in clif, clif.count('not compiled'))
    if a!=b:
        bad+=1
        if bad==1: print(src,a,b)
print('mismatches',bad,'of 350')
