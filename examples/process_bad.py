# Slow: runs 40 small programs one after another and reads what each one says.
import subprocess

total = 0
for i in range(40):
    answer = subprocess.run(["sh", "-c", f"sleep 0.005; echo {i}"], capture_output=True, text=True)
    total += int(answer.stdout)
print(total)
