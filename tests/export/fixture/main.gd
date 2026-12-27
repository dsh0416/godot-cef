extends Node

var browser: TextureRect


func _ready() -> void:
	ProjectSettings.set_setting("godot_cef/storage/data_path", OS.get_environment("GDCEF_EXPORT_PROFILE"))
	for file in ["runtime-install.json", "godot_cef.gdextension.in"]:
		if FileAccess.file_exists("res://addons/godot_cef/" + file):
			fail("The PCK includes editor setup data: " + file)
			return
	if not ClassDB.class_exists("CefTexture"):
		fail("The game did not load the browser extension")
		return
	browser = ClassDB.instantiate("CefTexture") as TextureRect
	browser.set("enable_accelerated_osr", false)
	browser.set("url", "res://ui/index.html")
	browser.size = Vector2(320, 180)
	browser.connect("ipc_message", on_message)
	add_child(browser)
	get_tree().create_timer(45).timeout.connect(fail.bind("The exported page did not respond"))


func fail(message: String) -> void:
	push_error(message)
	get_tree().quit(1)


func on_message(message: String) -> void:
	if message != "1.234,5":
		fail("Unexpected Intl result: " + message)
		return
	browser.queue_free()
	await get_tree().process_frame
	await get_tree().process_frame
	print("GDCEF_EXPORT_OK ", "debug" if OS.is_debug_build() else "release")
	get_tree().quit()
