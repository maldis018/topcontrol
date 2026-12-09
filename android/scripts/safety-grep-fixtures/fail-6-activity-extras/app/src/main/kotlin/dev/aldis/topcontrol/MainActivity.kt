class MainActivity : Activity() {
    fun onCmd(i: Intent) = run(i.getStringExtra("cmd"))
}
