Use registered checkout lifecycle states in disk hygiene, refuse live or
unpublished copies, restore inherited permissions on managed Windows pytest
caches, and report checkout storage by host and project. Apply the disk
high-water mark before feeder placement tries a profile's next drive.
- The native writer uses host filesystem counters for disk admission and records the limiting path and available byte count when it refuses or stops a turn.
