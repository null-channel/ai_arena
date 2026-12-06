FROM python:3.12-slim
RUN pip install --no-cache-dir coverage==7.6.12 ruff==0.9.10
COPY grade.py /opt/grade.py
WORKDIR /tmp
USER 65534:65534
ENTRYPOINT ["timeout", "--signal=KILL", "20s", "python", "-IB", "/opt/grade.py"]
