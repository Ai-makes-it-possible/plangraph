Limit writer repair rounds to three through one constant in the worker core, used by the
native writer, the batch brief, the batch step runner and the feeder start. A fourth repair
round is refused with round_cap, also after a resume or for a record saved under the old
limit, and queues one replan whose plan starts the writer runs.
