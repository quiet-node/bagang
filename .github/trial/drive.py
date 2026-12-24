import subprocess,os,sys,time
b,lo,hi=sys.argv[1],int(sys.argv[2]),int(sys.argv[3]); T=os.path.dirname(b); at=lo; out={}; end=time.time()+float(sys.argv[4])
f=f"{b}.part{lo}"
while at<hi and time.time()<end:
    try: subprocess.run([b,"reachable_trace" if os.environ.get("REACH") else "trace_histories"],env={**os.environ,"REACH_OUT":f,"REACH_FROM":str(at),"REACH_TO":str(hi),"TRACE_OUT":f,"TRACE_FROM":str(at),"TRACE_TO":str(hi)},capture_output=True,timeout=max(1,end-time.time()))
    except subprocess.TimeoutExpired: pass
    last=at-1
    for l in open(f):
        if l.endswith("\n"): n=int(l.split(":")[0]); out[n]=l; last=n
    at=last+2
open(f"{b}.res{lo}","w").writelines(out[k] for k in sorted(out)); print(os.path.basename(b),len(out),"histories")
