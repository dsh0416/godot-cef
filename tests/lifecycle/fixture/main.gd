extends Node

const SIZE := Vector2(320, 180)
var output := OS.get_environment("GDCEF_LIFECYCLE_OUTPUT")
var role := OS.get_environment("GDCEF_LIFECYCLE_ROLE")
var origin := OS.get_environment("GDCEF_LIFECYCLE_ORIGIN")


func _ready() -> void:
	Engine.max_fps = 60
	ProjectSettings.set_setting("godot_cef/storage/data_path", output.path_join("profile"))
	call_deferred("run")


func check(condition: bool, message: String) -> void:
	if not condition:
		push_error(message)
		get_tree().quit(1)


# The runner acknowledges actual JS reports and child process exits. Waiting a
# fixed number of frames here would miss slow browser or subprocess startup.
func wait_for(event: String) -> void:
	print("Waiting for ", event)
	var deadline := Time.get_ticks_msec() + (120000 if event == "peers-exited" else 60000)
	while not FileAccess.file_exists(output.path_join(event)):
		if Time.get_ticks_msec() > deadline:
			check(false, "Timed out waiting for " + event)
			return
		await get_tree().process_frame


func create_node(id: String, initial_size := SIZE) -> TextureRect:
	var browser := ClassDB.instantiate("CefTexture") as TextureRect
	browser.set("enable_accelerated_osr", false)
	browser.set("url", origin + "/" + id)
	browser.size = initial_size
	add_child(browser)
	return browser


func release_node(browser: TextureRect) -> void:
	var id := browser.get_instance_id()
	browser.queue_free()
	await get_tree().process_frame
	await get_tree().process_frame
	check(not is_instance_id_valid(id), "CefTexture survived queue_free")


func zero_layout(id: String) -> TextureRect:
	var browser := create_node(id, Vector2.ZERO)
	for frame in range(8):
		await get_tree().process_frame
		check(browser.size == Vector2.ZERO, "Fixture must stay at zero size before layout")
	check(not FileAccess.file_exists(output.path_join("profile/.godot-cef.lock")),
		"CEF acquired the profile while the control was still zero-sized")
	return browser


func run_owner() -> void:
	# A container can release its child before ever giving it a drawable size.
	var discarded := await zero_layout("discarded")
	await release_node(discarded)
	var first := await zero_layout("first")
	first.size = SIZE
	await wait_for("first-ready")

	# The node and resource share CEF but have independent lifetimes and hooks.
	var second: Object = ClassDB.instantiate("CefTexture2D")
	second.set("enable_accelerated_osr", false)
	second.set("texture_size", Vector2i(SIZE))
	second.set("url", origin + "/second")
	await wait_for("second-ready")
	first.call("eval", "report('both')")
	await wait_for("first-both")
	await release_node(first)
	second.call("eval", "report('survived')")
	await wait_for("second-survived")
	var id := second.get_instance_id()
	second = null
	await get_tree().process_frame
	check(not is_instance_id_valid(id), "CefTexture2D survived its last reference")

	var rebuilt := create_node("rebuilt")
	await wait_for("rebuilt-ready")
	await wait_for("peers-exited")
	rebuilt.call("eval", "report('survived')")
	await wait_for("rebuilt-survived")
	await release_node(rebuilt)


func run() -> void:
	if role == "owner":
		await run_owner()
	else:
		if role != "restart":
			await wait_for("rebuilt-ready")
		var browser := create_node(role)
		await wait_for(role + "-ready")
		browser.call("eval", "report('alive')")
		await wait_for(role + "-alive")
		await release_node(browser)
	print("GDCEF_LIFECYCLE_OK ", role)
	get_tree().quit()
