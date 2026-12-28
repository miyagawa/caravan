# caravan: two targets that depend on each other (ExtUtils::MakeMaker and Encode) install.
# From cpm's t/41_issue.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

# ExtUtils::MakeMaker depends on Encode
# https://metacpan.org/release/BINGOS/ExtUtils-MakeMaker-7.78/source/META.json#L39
#
# Encode depends on ExtUtils::MakeMaker
# https://metacpan.org/release/DANKOGAI/Encode-3.24/source/META.json#L30
my $app = cli();
my $lib = $app->dir->child("lib");
# --reinstall: both are built even when the perl's own copy is CPAN's newest (perl 5.44 has
# ExtUtils::MakeMaker 7.78), so the two depending on each other is still what's tested
$app->run("lib", "install", "--reinstall", "-L", "lib", "ExtUtils::MakeMaker", "Encode");
is $app->exit_code, 0 or diag $app->stderr;
ok module_file($lib, "ExtUtils::MakeMaker"), "ExtUtils::MakeMaker in the lib";
ok module_file($lib, "Encode"), "Encode in the lib";
ok installed_version($lib, "ExtUtils-MakeMaker"), "the ExtUtils-MakeMaker dist installed";
ok installed_version($lib, "Encode"), "the Encode dist installed";

done_testing;
