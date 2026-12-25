from q import *
# case 1 of #432 after r moved, p and q kept apart: t1 = q (account 2), t2 = r with p's report
def case(rename=False):
    c=base(); tx(c,1,1); tx(c,2,2); tx(c,3,2)
    ln(c,1,1,'A','p',7); ln(c,1,2,'B','r',7)
    if rename: ln(c,1,1,'A','p2',7)
    ln(c,2,1,'A2','q'); x='p2' if rename else 'p'
    ln(c,3,1,'A',x); ln(c,3,2,'B','r'); ln(c,3,2,'C','r'); return c
for r in (False,True): show(case(r),'case 1'+(' with p renamed' if r else ''))
c=case(True)
c.execute("insert into file_imports(id,account_id,file_name,format,imported_at,excluded) values(1,2,'f','csv',1,0)")
for t in (2,3): c.execute("insert into transaction_links(transaction_id,file_import_id) values(?,1)",(t,))
show(c,'a file with both purchases'); c.execute("update file_imports set excluded=1"); show(c,'file excluded'); c.execute("update file_imports set excluded=0"); show(c,'exclusion undone')
c=case(True); c.execute("update transactions set duplicate_of_id=2 where id=3"); show(c,'owner marks r a duplicate of q'); c.execute("update transactions set duplicate_of_id=null where id=3"); show(c,'mark undone')
# one purchase, two identifiers that once shared a transaction, now on two copies
c=base(); tx(c,1,1); tx(c,2,1); ln(c,1,1,'A','p',6); ln(c,1,1,'An','p2'); ln(c,2,1,'A','p'); show(c,'one purchase, p and p2 once on one transaction, two copies')
for s in ("delete from transaction_links","update transaction_links set transaction_id=1 where id=3"):
    try: c.execute(s); print('NOT refused',s)
    except Exception as e: print('refused:',s,'|',e)
