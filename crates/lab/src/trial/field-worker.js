"use strict";

// Only the registration is used as a marker. Keep this worker idle.
self.addEventListener("install", event => event.waitUntil(self.skipWaiting()));
