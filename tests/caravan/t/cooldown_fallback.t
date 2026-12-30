# caravan: under a cooldown, the resolver's fallback pass (after the engine ran, when it counted a
# build-only dependency as satisfied) takes the engine's picks for the modules the snapshot
# doesn't pin; it refused them all, so `caravan install --cooldown 3d` failed with "didn't
# install" (PER-119). The cooldown exempts a module: caravan update --cooldown-exempt X X takes it.
# Cpanel-JSON-XS 4.86 was released 2026-12-23 (4.85 on 2026-12-13); the clock is set a day later.
# The cooldown holds a later release back too, as the fixed clock puts it in the future, and
# the exemption takes CPAN's latest, whatever it is now: newer than 4.85.
use strict;
use Test::More;
use version ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };
local $ENV{CARAVAN_COOLDOWN_NOW} = 1798049356 + 86400;

# Apache::LogFormat::Compiler builds with Module::Build::Tiny: a build-only dependency
$app->write_cpanfile("requires 'JSON::MaybeXS';\nrequires 'Apache::LogFormat::Compiler';\n");
$app->run("install", "--cooldown", "3d");
is $app->exit_code, 0, "install --cooldown" or diag $app->stderr;
like $snap->(), qr/^  Cpanel-JSON-XS-4\.85$/m, "the cooldown holds 4.86 back";

$app->run("update", "--cooldown", "3d", "--cooldown-exempt", "Cpanel::JSON::XS", "Cpanel::JSON::XS");
is $app->exit_code, 0, "update --cooldown-exempt X X" or diag $app->stderr;
my($taken) = $snap->() =~ /^  Cpanel-JSON-XS-(\S+)$/m;
ok $taken && version->parse($taken) > version->parse('4.85'), "takes the release the cooldown held back";
like $app->stderr, qr/^ ~ Cpanel-JSON-XS 4\.85 -> \Q$taken\E$/m;

done_testing;
