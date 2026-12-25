import re,json,sys
import os; HERE=os.path.dirname(os.path.abspath(__file__)); sys.path.insert(0,HERE)
from sch import db
import subprocess
from sch import show_file
SRC=show_file('src/storage/owner_undo.rs')
OLD=re.search(r'COUNTED_BEYOND_REPORTED: &str = "(.*?)";',SRC,re.S).group(1)
NEW=OLD.replace("links.file_import_id AS import_id,","links.file_import_id AS import_id, links.source_identifier AS identifier,").replace("links.provider_account, links.file_import_id,\n             copies.id","links.provider_account, links.file_import_id, links.source_identifier,\n             copies.id")
NEW=NEW.replace("SELECT account_id, amount, posted_date, count(*) AS copies FROM reached","SELECT account_id, amount, posted_date, count(DISTINCT id) AS copies FROM reached").replace("GROUP BY account_id, amount, posted_date, connection_id, provider_account, import_id\n","""GROUP BY account_id, amount, posted_date, connection_id, provider_account, import_id
         UNION ALL
         SELECT account_id, amount, posted_date, count(DISTINCT id) FROM reached
         WHERE connection_id IN (SELECT id FROM provider_connections WHERE removed_at IS NOT NULL)
             AND NOT EXISTS (
                 SELECT 1 FROM reached AS other
                 JOIN transaction_links AS once ON once.provider_connection_id = other.connection_id
                     AND once.source_identifier = other.identifier
                 JOIN transaction_links AS beside ON beside.transaction_id = once.transaction_id
                     AND beside.provider_connection_id = once.provider_connection_id
                 WHERE other.connection_id = reached.connection_id AND other.id < reached.id
                     AND other.account_id = reached.account_id AND other.amount = reached.amount AND other.posted_date = reached.posted_date
                     AND beside.source_identifier = reached.identifier
             )
         GROUP BY account_id, amount, posted_date, connection_id
""")
assert NEW!=OLD and NEW.count('identifier')>5
def base():
    c=db()
    for t in list(c.execute("select name from sqlite_schema where type='trigger' and name like '%never%'")): pass
    for i,rem in ((1,5),(2,None)): c.execute("insert into provider_connections(id,environment,provider_item,access_token,cursor,history_complete,created_batch_id,removed_at) values(?,'sandbox',?,'x','',1,1,?)",(i,'i%d'%i,rem))
    for a in (1,2): c.execute("insert into accounts(id,name,closed) values(?,?,0)",(a,'a%d'%a))
    return c
def tx(c,i,acct): c.execute("insert into transactions(id,account_id,amount,posted_date,description,state) values(?,?,500,'2026-01-02','x','posted')",(i,acct))
def ln(c,t,conn,feed,ident,rem=None): c.execute("insert into transaction_links(transaction_id,provider_connection_id,provider_account,source_identifier,removed_at) values(?,?,?,?,?)",(t,conn,feed,ident,rem))
def beyond(c):
    ids=c.execute("select json_group_array(id) from counted_transactions").fetchone()[0]
    return [[r[0] for r in c.execute(q,(ids,))] for q in (OLD,NEW)]
def show(c,l): print('%-62s today %-8s rule 3 %-8s counted %d'%((l,)+tuple(map(str,beyond(c)))+(c.execute('select coalesce(sum(amount),0) from counted_transactions').fetchone()[0],)))
