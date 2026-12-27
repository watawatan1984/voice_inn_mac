"""Starts the unchanged original with the stand-ins, talking to the test server.

usage: run_original.py DIRECTORY_OF_THE_ORIGINAL"""

import functools
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [os.path.join(here, "stand_ins"), sys.argv[1]]

from google import genai

genai.Client = functools.partial(genai.Client, http_options={"base_url": os.environ["GOOGLE_GEMINI_BASE_URL"]})

from src.main import main

main()
