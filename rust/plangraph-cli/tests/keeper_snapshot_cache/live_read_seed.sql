INSERT INTO items (key,project,id,kind,state,title,description,done_criteria,note,owner,
                   priority,epoch,round,operator,estimate_h)
SELECT 'demo:K'||n,'demo','K'||n,
       (ARRAY['lane','gate','goal','question','decision','operator_task','loop'])[1+(n-1)%7],
       CASE WHEN n<=3169 THEN 'done' WHEN n<=5052 THEN 'open'
            WHEN n<=6580 THEN 'cancelled' WHEN n<=6735 THEN 'claimed' ELSE 'in_review' END,
       'Card '||n,
       (SELECT left(string_agg(md5(n::text||':'||line), ' ' ORDER BY line),
                    CASE WHEN n=1 THEN 35000 ELSE 2270+(n%401)-200 END)
        FROM generate_series(1, CASE WHEN n=1 THEN 1061 ELSE 78 END) AS line)
           ||' D-1',
       'Verify the recorded proof and the required review.',
       'Working note for the current epoch.',
       CASE WHEN n%2=0 THEN 'reader' ELSE 'tester' END,n%10,2,2,
       (n%9=0)::int,1+n%6
FROM generate_series(1,6738) AS n;

INSERT INTO edges(src,dst)
SELECT 'demo:K'||n,'demo:K'||dependency
FROM generate_series(30,6738) AS n
CROSS JOIN LATERAL unnest(ARRAY[n-1,1+(n-1)/3]) AS dependency WHERE n%3<>0;
INSERT INTO keeper_deployed_edges(src,dst)
SELECT src,dst FROM edges WHERE substring(src from 7)::int%5=0;
UPDATE items SET corrects='demo:K29', fixes='demo:K30' WHERE key='demo:K1';

INSERT INTO aliases(old_key,new_key)
SELECT 'demo:OLD'||n,'demo:K'||n FROM generate_series(1,172) AS n;
INSERT INTO decision_rows(id,project,line,kind,recorded_by)
SELECT n,'demo','| D-'||n||' | fixture | Fixture decision for demo:K'||n||'. |',
       'decision','router' FROM generate_series(1,995) AS n;

-- The close writer uses the same proof in evidence and in the deployment projection.
CREATE TEMP TABLE fixture_landings ON COMMIT DROP AS
SELECT n, 'demo:K'||n AS key, lpad(to_hex(n),40,'0') AS head,
       lpad(to_hex(n+10000),40,'0') AS merge_sha,
       jsonb_build_object('pr',n,'head',lpad(to_hex(n),40,'0'),
                          'merge_sha',lpad(to_hex(n+10000),40,'0'),
                          'merged_at','2023-11-14T00:00:00Z') AS proof,
       (ARRAY['unknown','nothing_to_deploy','pending','deployed'])[1+(n-1)%4] AS disposition
FROM generate_series(1,3169) AS n;

INSERT INTO evidence(key,epoch,kind,ref,verified,detail,at)
SELECT key,2,'commit+ci',jsonb_build_object('prs',jsonb_build_array(proof))::text,1,
       repeat('verified landing proof ',19),'2023-11-14T00:00:00Z'
FROM fixture_landings;

INSERT INTO events(seq,key,ts,actor,type,payload,prev_hash,hash)
SELECT step*6738+n,i.key,'2023-11-14T00:00:00Z','router',
       CASE step
         WHEN 0 THEN 'item_created' WHEN 1 THEN 'item_defined'
         WHEN 2 THEN 'submitted' WHEN 3 THEN 'review_verdict'
         WHEN 4 THEN CASE WHEN l.key IS NULL THEN 'priority_set' ELSE 'evidence_added' END
         WHEN 5 THEN CASE i.state WHEN 'done' THEN 'review_passed'
                                  WHEN 'cancelled' THEN 'cancelled' ELSE 'priority_set' END
         ELSE 'incident_appended'
       END,
       CASE
         WHEN step=0 THEN jsonb_build_object('description',i.description,'title',i.title)
         WHEN step=3 THEN '{"epoch":2,"round":2,"reviewer":"reviewer","family":"teamC","ok":true}'
         WHEN step=4 AND l.key IS NOT NULL THEN
           jsonb_build_object('kind','commit+ci','verified',true,
                              'ref',jsonb_build_object('prs',jsonb_build_array(l.proof)))
         WHEN step=5 AND i.state='cancelled' THEN '{"reason":"Fixture cancellation"}'
         WHEN step=6 THEN '{"text":"Fixture incident"}'
         ELSE '{}'
       END::text,
       CASE WHEN step=0 AND n=1 THEN '' ELSE 'fixture-'||(step*6738+n-1) END,
       'fixture-'||(step*6738+n)
FROM generate_series(0,6) AS step
CROSS JOIN generate_series(1,6738) AS n
JOIN items i ON i.key='demo:K'||n
LEFT JOIN fixture_landings l ON l.n=n
WHERE step*6738+n<=47114;

INSERT INTO keeper_deployment(key,epoch,close_seq,disposition,landing,duties,reason)
SELECT key,2,5*6738+n,disposition,jsonb_build_array(proof),
       CASE WHEN disposition IN ('pending','deployed') THEN
           jsonb_build_array(jsonb_build_object('host','fixture','unit','keeper',
                       'disposition',disposition)) ELSE '[]'::jsonb END,
       CASE WHEN disposition='unknown' THEN 'ordinary_landed_review' END
FROM fixture_landings;
INSERT INTO keeper_deployment_audit(key,event_seq,kind,detail)
SELECT key,5*6738+n,'classified',jsonb_build_object('disposition',disposition)
FROM fixture_landings;

INSERT INTO landing_trains(repo,pr,base,head,manifest,merged,cursor)
SELECT 'demo',n,lpad(to_hex(n-1),40,'0'),head,
       jsonb_build_object('batch_key','fixture-'||n,'deploy_required',true,'parts',
          jsonb_build_array(jsonb_build_object('pr',n,'head',head,'review_runs',
             jsonb_build_object(key,jsonb_build_array('fixture-review-'||n)))))::text,
       merge_sha,4
FROM fixture_landings;
-- A live candidate sees prepared claim witnesses alongside settled history.
INSERT INTO landing_trains(repo,pr,base,head,manifest)
VALUES ('demo',3170,lpad('0',40,'0'),lpad('1',40,'1'),
        '{"batch_key":"fixture-open","parts":[{"pr":3171,"head":"fixture","review_runs":{"demo:K3200":["fixture-review"]}}]}');

INSERT INTO attempts(id,key,n,exit_class,harness,model,tokens_in,tokens_out,cost)
SELECT n,'demo:K'||n,1,'ok','fixture','fixture-model',1200,200,0.01
FROM generate_series(1,6738,5) AS n;

ANALYZE items; ANALYZE edges; ANALYZE events; ANALYZE evidence; ANALYZE attempts;
ANALYZE aliases; ANALYZE decision_rows; ANALYZE keeper_deployment;
ANALYZE keeper_deployed_edges; ANALYZE keeper_deployment_audit; ANALYZE landing_trains;
