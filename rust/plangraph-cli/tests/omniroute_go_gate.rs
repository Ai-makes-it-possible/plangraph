/// A successful process exit alone provides no evidence that Python executed the probe.
#[test]
fn powershell_go_gate_requires_interpreter_output() {
    let gate = include_str!("../../../deploy/omniroute/lib/invoke-go-gate.ps1");
    let probe = gate.split_once("function Get-AutoOSPython {").unwrap().1;
    let probe = probe.split_once("\n}").unwrap().0;
    let expected = probe
        .lines()
        .find_map(|line| line.trim().strip_prefix("$expected = '"))
        .and_then(|value| value.strip_suffix('\''))
        .unwrap();
    assert!(expected.parse::<u32>().is_ok());
    assert!(probe.contains("$proof = & $c -c \"print($expected)\""));
    assert!(probe.contains("$LASTEXITCODE -eq 0 -and $proof -ceq $expected"));
}
