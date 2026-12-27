import sys; sys.path.insert(0,'.')
import time,lazyrun as Z, project, signal
from gen import Gen
for seed in range(0,25):
    fs=Gen(seed).project(); t=time.process_time(); project.evaluate(fs); a=time.process_time()-t; t=time.process_time()
    def h(*_): raise TimeoutError
    signal.signal(signal.SIGALRM,h); signal.alarm(20)
    try: Z.run(fs); b=time.process_time()-t
    except TimeoutError: b=-1
    signal.alarm(0); print(seed,'%.3f %.3f'%(a,b),flush=True)
