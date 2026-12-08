-- the download worker asks for the next queued track every second; without this each ask
-- scans every track. Partial, so it only ever holds the handful of pending rows
CREATE INDEX IF NOT EXISTS idx_tracks_download_pending ON tracks(download_status)
WHERE download_status IN ('Queued', 'Downloading');
