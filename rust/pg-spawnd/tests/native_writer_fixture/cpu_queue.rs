//! Drive CPU refusal, cancellation and recovery through the real writer admission and receipt.

pub const SCRIPT: &str = r#"
async def spawn_after_cpu_queue(service, payload):
    from plangraph.spawner.run_refusal import remote_refusal_fields

    proc = root/'fixture-proc'
    (proc/'pressure').mkdir(parents=True)
    load = proc/'loadavg'
    cpu = proc/'pressure/cpu'
    load.write_text('0.00 0.00 0.00 1/1 1\n')
    def pressure(value):
        cpu.write_text(f'some avg10=0.00 avg60={value:.2f} avg300=0.00 total=1\n')

    with patch.dict(os.environ, PLANGRAPH_PROC_ROOT=str(proc), PLANGRAPH_ADMISSION_WAIT_S='0'):
        pressure(20)
        refused = await service.spawn(**payload)
        assert refused['status'] == 'refused' and refused['error'] == 'cpu_short: some avg60 20.00 >= 20.00 percent', refused
        # Accept an older target's typed refusal even without the writer-place envelope.
        target = dict(refused, reason='cpu_short')
        assert remote_refusal_fields(target, True, 'sandbox_unavailable:') == ('no_writer_place', target)
        pressure(0)
        load.write_text('1000000.00 0.00 0.00 1/1 1\n')
        loaded = await service.spawn(**payload)
        assert loaded['status'] == 'refused' and loaded['error'].startswith('cpu_load: load '), loaded
        target = dict(loaded, reason='cpu_load')
        assert remote_refusal_fields(target, True, 'sandbox_unavailable:') == ('no_writer_place', target)
        # A controller can record a wait for a remote destination while its own CPU is full.
        remote = seat_spawn._open_queue(service, 'implement', overflow.Decision(None, 'remote pending'),
                                        1, card=payload['card'], options=payload,
                                        placement=dict(host='worker', reason='remote pending'))
        assert remote['status'] == 'queued' and remote['placement']['host'] == 'worker', remote
        seat_spawn._close_queue(service, remote)
        load.write_text('0.00 0.00 0.00 1/1 1\n')

    for cancel in (True, False):
        pressure(20)
        observed = []
        def during_wait(delay):
            queued = [row for row in service.ps()['runs'] if row['status'] == 'queued']
            assert len(queued) == 1 and 0 < delay <= 2, (queued, delay)
            row = queued[0]
            assert row['reason'] == 'no_writer_place' and row['queue_position'] == 1, row
            assert not observed, observed
            observed.append(row)
            if cancel:
                result = asyncio.run(service.cancel(row['run_id']))
                assert result['status'] == 'cancelled', result
            pressure(0)
            if not cancel:
                # A poll longer than the remaining window still resamples after a bounded sleep.
                time.sleep(delay)

        with patch.dict(os.environ, PLANGRAPH_PROC_ROOT=str(proc),
                        PLANGRAPH_ADMISSION_WAIT_S='2', PLANGRAPH_ADMISSION_POLL_S='60'), (
             patch.object(seat_spawn, '_sleep', side_effect=during_wait)):
            run = await admitted_spawn(service, payload)
        assert len(observed) == 1, (run, observed)
        queued = service.result(observed[0]['run_id'])
        assert queued['started'] == observed[0]['started'], queued
        if cancel:
            assert run['run_id'] == queued['run_id'] and queued['status'] == 'cancelled', (run, queued)
            assert not service.tasks, service.tasks
        else:
            assert queued['status'] == 'completed' and queued['child_run_id'] == run['run_id'], (queued, run)
            assert set(service.tasks) == {run['run_id']}, service.tasks
    return run
"#;
