extends Node

var origin := OS.get_environment("GDCEF_ORIGIN")
var output := OS.get_environment("GDCEF_OUTPUT")
var browser
var messages: Array[String] = []
var matches: Array[Vector2i] = []
var requests: Array = []
var completed := {}
var rejected_id := -1


func _ready() -> void:
	Engine.max_fps = 60
	browser = ClassDB.instantiate(OS.get_environment("GDCEF_CLASS"))
	browser.enable_accelerated_osr = false
	browser.dialog_policy = 1
	browser.js_dialog_requested.connect(_report)
	browser.url = origin + "/a"
	if browser is CefTexture:
		browser.size = Vector2(640, 360)
		browser.find_result.connect(func(count, index, final):
			if final:
				matches.append(Vector2i(count, index)))
		browser.download_requested.connect(func(info): requests.append(info))
		browser.download_updated.connect(func(info):
			if info.is_complete:
				completed[info.id] = info)
		add_child(browser)
	else:
		browser.texture_size = Vector2i(640, 360)
	await expect_page("/a")
	await navigation()
	await listeners()
	await prompt()
	await resources()
	if browser is CefTexture:
		await cookies()
		await downloads()
		browser.queue_free()
	else:
		browser.shutdown()
	browser = null
	await get_tree().process_frame
	print("GDCEF_PASS")
	get_tree().quit()


# Both adapters expose JavaScript dialogs. Record the page's own observation
# even on the Resource, which does not provide load_finished or ipc_message.
func _report(info) -> void:
	messages.append(info.message_text)
	check(browser.continue_js_dialog(info.request_id, true, ""), "dismiss report")


func check(ok: bool, label: String) -> void:
	if not ok:
		push_error("Failed: " + label)
		get_tree().quit(1)


func until(condition: Callable, label: String) -> void:
	var deadline := Time.get_ticks_msec() + 45000
	while not condition.call():
		if Time.get_ticks_msec() >= deadline:
			check(false, "timeout waiting for " + label)
			return
		await get_tree().process_frame


func expect_message(expected: String) -> void:
	await until(func(): return not messages.is_empty(), expected)
	var actual = messages.pop_front()
	check(actual == expected, "expected JS report %s, got %s" % [expected, actual])


func expect_page(path: String) -> void:
	await expect_message(path)
	await until(func(): return not browser.is_loading(), "navigation completion")
	check(browser.url == origin + path, "current URL " + path)


func navigation() -> void:
	print("Checking browser history, reload and zoom")
	browser.url = origin + "/b"
	await expect_page("/b")
	check(browser.can_go_back() and not browser.can_go_forward(), "back history")
	browser.go_back()
	await expect_page("/a")
	check(browser.can_go_forward(), "forward history")
	browser.go_forward()
	await expect_page("/b")
	browser.reload()
	await expect_page("/b")
	browser.reload_ignore_cache()
	await expect_page("/b")
	browser.set_zoom_level(1.0)
	await until(func(): return is_equal_approx(browser.get_zoom_level(), 1.0), "zoom in")
	browser.set_zoom_level(0.0)
	await until(func(): return is_zero_approx(browser.get_zoom_level()), "reset zoom")

	if browser is CefTexture:
		browser.find_text("Needle", true, true)
		# Chromium can initially report a count with no active selection.
		var first := await find_ordinal()
		browser.find_next()
		var second := await find_ordinal()
		check(second == first % 2 + 1, "advance to the next result")
		browser.find_previous()
		var previous := await find_ordinal()
		check(previous == 3 - second, "move back or wrap to the last result")
		browser.stop_finding()

	browser.url = origin + "/stall"
	await until(func(): return browser.is_loading() and browser.url == origin + "/stall", "open response")
	browser.stop_loading()
	await until(func(): return not browser.is_loading(), "cancel loading")
	browser.url = origin + "/a"
	await expect_page("/a")


func find_ordinal() -> int:
	await until(func(): return not matches.is_empty(), "final find result")
	var result = matches.pop_front()
	check(result.x == 2 and result.y in [0, 1, 2], "case-sensitive find result " + str(result))
	return result.y


func cookies() -> void:
	print("Checking CookieManager callbacks and HttpOnly filtering")
	for key in ["visible", "secret"]:
		check(browser.set_cookie(browser.url, key, "v", "", "/", false, key == "secret"), "set cookie")
		check(await browser.cookie_set, "cookie_set")
	check(browser.flush_cookies(), "flush cookies")
	await browser.cookies_flushed
	check(browser.get_cookies(browser.url, false), "query script-visible cookies")
	var visible = await browser.cookies_received
	check(visible.size() == 1 and visible[0].name == "visible" and visible[0].value == "v", "filter HttpOnly")
	browser.eval("alert(document.cookie)")
	await expect_message("visible=v")
	check(browser.get_cookies(browser.url, true), "query all cookies")
	var both = await browser.cookies_received
	check(both.size() == 2, "include HttpOnly")
	check(browser.delete_cookies(browser.url, "visible"), "delete by name")
	check(await browser.cookies_deleted == 1, "single delete count")
	check(browser.get_all_cookies(), "visit remaining cookie")
	var rest = await browser.cookies_received
	check(rest.size() == 1 and rest[0].name == "secret" and rest[0].httponly, "remaining HttpOnly cookie")
	check(browser.clear_cookies(), "clear cookies")
	check(await browser.cookies_deleted == 1, "clear count")
	check(browser.get_all_cookies(), "visit empty store")
	var empty = await browser.cookies_received
	check(empty.is_empty(), "empty visitor must complete")


func downloads() -> void:
	print("Checking rejected and accepted attachment downloads")
	for path in ["/decline", "/accept"]:
		var destination := output.path_join(path.substr(1) + ".bin")
		browser.url = origin + path
		await until(func(): return not requests.is_empty(), "download_requested " + path)
		if requests.is_empty():
			return
		var request = requests.pop_front()
		check(request.url == origin + path and request.suggested_file_name == "fixture.bin", "attachment metadata")
		check(browser.is_download_pending(request.id), "pending download")
		if path == "/decline":
			rejected_id = request.id
			check(browser.cancel_download(request.id), "cancel pending download")
		else:
			check(not browser.continue_download(request.id, "relative.bin"), "reject relative path")
			check(browser.continue_download(request.id, destination), "continue pending download")
		check(not browser.is_download_pending(request.id), "decision consumed")
		check(not browser.cancel_download(request.id), "duplicate cancellation")
		check(not browser.continue_download(request.id, destination), "duplicate acceptance")
		if path == "/accept":
			await until(func(): return completed.has(request.id), "download completion")
			check(completed[request.id].received_bytes == 6, "received byte count")
			check(FileAccess.get_file_as_bytes(destination) == PackedByteArray([0, 255, 32, 65, 0, 127]), "binary attachment")
	check(not completed.has(rejected_id), "declined download did not complete")
	check(not FileAccess.file_exists(output.path_join("decline.bin")), "declined download created no file")

func listeners() -> void:
	print("Checking V8 listener registration and document replacement")
	for generation in [1, 2]:
		if generation == 2:
			browser.reload()
			await expect_page("/a")
		browser.eval("""
			(() => {
				const api = window.ipcMessage;
				const events = [];
				const once = value => {
					events.push("once-" + value);
					api.removeListener(once);
				};
				const keep = value => {
					events.push("keep-" + value);
					if (value === "end") {
						setTimeout(() => alert([api.hasListener(once), ...events].join()), 0);
					}
				};
				api.addListener(once);
				api.addListener(keep);
				api.addListener(keep);
				alert("registered-" + api.hasListener(once) + "-" + api.hasListener(keep));
			})()
		""")
		await expect_message("registered-true-true")
		browser.send_ipc_message(str(generation))
		browser.send_ipc_message("end")
		await expect_message("false,once-%d,keep-%d,keep-end" % [generation, generation])


func prompt() -> void:
	print("Checking a non-media permission and the live profile setting")
	var page: String = browser.url
	check(browser.get_permission_setting("notifications", "res://local", page) == "invalid_url", "non-HTTP origin")
	check(browser.get_permission_setting("unsupported", page, page) == "unsupported", "unknown permission")
	var previous: String = browser.get_permission_setting("notifications", page, page)
	check(previous in ["default", "ask"], "fresh notification setting: " + previous)
	# Chromium may itself suppress a prompt in a windowless browser. Test
	# the observable denial here and the callback path in permissions.rs.
	browser.permission_policy = 0
	browser.eval("Notification.requestPermission().then(value => alert('notifications-' + value))")
	await expect_message("notifications-denied")
	check(browser.permission_policy == 0, "query does not change browser policy")


func resources() -> void:
	print("Checking res:// and user:// file bodies and range responses")
	var dir := "user://gdcef-%s-%s" % [OS.get_process_id(), Time.get_ticks_usec()]
	if DirAccess.make_dir_absolute(dir) != OK:
		check(false, "create temporary user fixture")
		return
	for name in ["index.html", "payload.txt"]:
		check(DirAccess.copy_absolute("res://ranges/" + name, dir + "/" + name) == OK, "copy " + name)
	for path in ["res://ranges", dir]:
		browser.url = path + "/index.html"
		await expect_message(path + ":200=abcdefghij,206=cdef,416=")
	browser.url = origin + "/a"
	await expect_page("/a")
	for name in ["index.html", "payload.txt"]:
		check(DirAccess.remove_absolute(dir + "/" + name) == OK, "remove " + name)
	check(DirAccess.remove_absolute(dir) == OK, "remove user fixture")
