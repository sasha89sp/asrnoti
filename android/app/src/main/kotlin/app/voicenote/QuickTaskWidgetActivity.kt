package app.voicenote

import android.app.Activity
import android.os.Bundle
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.RadioGroup

/**
 * Lightweight translucent dialog Activity launched by clicking "+" on the Android Home-Screen Widget.
 */
class QuickTaskWidgetActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_quick_task_widget)

        val input = findViewById<EditText>(R.id.quick_task_input)
        val dueGroup = findViewById<RadioGroup>(R.id.quick_task_due_group)
        val btnCancel = findViewById<Button>(R.id.btn_quick_cancel)
        val btnAdd = findViewById<Button>(R.id.btn_quick_add)

        fun submit() {
            val title = input.text?.toString()?.trim().orEmpty()
            if (title.isEmpty()) {
                input.requestFocus()
                return
            }
            val duePreset = when (dueGroup.checkedRadioButtonId) {
                R.id.rb_due_tomorrow -> "tomorrow"
                R.id.rb_due_none -> "none"
                else -> "today"
            }
            val live = NativeBridge.isHostInitialized()
            TasksWidgetStorage.recordQuickTaskOptimistic(
                applicationContext,
                title,
                duePreset,
                recordPending = !live
            )
            if (live) {
                NativeBridge.pushAction("create_quick_task", "$title\n$duePreset")
            }
            VoiceNoteWidgetProvider.notifyAllWidgets(applicationContext)
            PermissionOnboardingHelper.triggerHapticPulse(applicationContext, doublePulse = false)
            finish()
        }

        btnCancel.setOnClickListener { finish() }
        btnAdd.setOnClickListener { submit() }
        input.setOnEditorActionListener { _, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_DONE) {
                submit()
                true
            } else {
                false
            }
        }
        input.requestFocus()
    }
}
