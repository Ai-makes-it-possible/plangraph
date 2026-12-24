The feeder's spawn request carries its writer cap, and the native admission checks
it under its lock against every writer on the computer, hand starts included. Hand
registrations take the same lock. A writer that registers after the feeder's last
count now stops the spawn with `no_writer_place`. A stopped or ended run holds no
place, and a run record that cannot be read refuses the start and names its path.
