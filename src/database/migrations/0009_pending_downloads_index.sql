-- the download worker polls for the next queued track every second
CREATE INDEX IF NOT EXISTS idx_tracks_download_pending ON tracks(download_status)
WHERE download_status IN ('Queued', 'Downloading');
