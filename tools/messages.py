"""Language selection for the development tools' messages."""
import argparse
import os


lang = (os.environ.get("LC_ALL") or os.environ.get("LC_MESSAGES") or
        os.environ.get("LANG") or "").lower()
JAPANESE = lang == "ja" or lang.startswith(("ja_", "ja-", "ja.", "ja@"))


def translate(ja, en):
    return ja if JAPANESE else en


class ArgumentParser(argparse.ArgumentParser):
    def __init__(self, description):
        super().__init__(description=description, add_help=False)
        self._positionals.title = translate("位置引数", "positional arguments")
        self._optionals.title = translate("オプション", "options")
        self.add_argument("-h", "--help", action="help",
                          help=translate("ヘルプを表示して終了", "show this help message and exit"))

    def format_usage(self):
        return self._usage_language(super().format_usage())

    def format_help(self):
        return self._usage_language(super().format_help())

    @staticmethod
    def _usage_language(text):
        return text.replace("usage: ", "使い方: ", 1) if JAPANESE else text
