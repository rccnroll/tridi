-- tridi's previewer for yazi: the file manager's thumbnail, drawn by
-- `tridi thumb` into yazi's cache and shown as an image, as yazi's own
-- magick previewer does. `tridi theme` writes it to
-- ~/.config/yazi/plugins/tridi.yazi/ with the rules in yazi.toml that send
-- our extensions here. Thumbnails are transparent and the same on any theme,
-- so there is one cache entry per file.
-- No preloader: a STEP file can take 15 s on every core, too much to spend
-- on files nobody looked at.

local M = {}

local function cache(job)
	-- 2: thumbnails without a theme, so 3.2's cached previews (0 light, 1 dark) are never reused
	return ya.file_cache { file = job.file, skip = 2 }
end

function M:peek(job)
	local start, out = os.clock(), cache(job)
	if not out then
		return
	end

	local ok, err = self:preload(job)
	if not ok or err then
		return ya.preview_widget(job, err)
	end

	ya.sleep(math.max(0, rt.preview.image_delay / 1000 + start - os.clock()))

	local _, err = ya.image_show(out, job.area)
	ya.preview_widget(job, err)
end

function M:seek() end

-- Draws the thumbnail once; a file tridi can't read is done too, with its
-- error shown in place of the preview (retrying would fail the same way).
function M:preload(job)
	local out = cache(job)
	if not out or fs.cha(out) then
		return true
	end

	local size = math.min(rt.preview.max_width, rt.preview.max_height)
	local output, err = Command("tridi")
		:arg("thumb")
		:arg({ tostring(job.file.path), tostring(out), tostring(size) })
		:stderr(Command.PIPED)
		:output()
	if not output then
		return true, Err("cannot run `tridi`: %s", err)
	elseif not output.status.success then
		return true, Err("`tridi thumb` failed: %s", output.stderr)
	end
	return true
end

return M
