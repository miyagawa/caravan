# bead: under a cooldown, the resolver's fallback pass (after the engine ran, when it counted a
# build-only dependency as satisfied) takes the engine's picks for the modules the snapshot
# doesn't pin; it refused them all, so `bead install --cooldown 3d` failed with "didn't
# install" (PER-119). The cooldown exempts a module: bead update --cooldown-exempt X X takes it.
# Cpanel-JSON-XS 4.86 was released 2026-12-23 (4.85 on 2026-12-13); the clock is set a day later.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();
my $app = cli();
my $snap = sub { $app->dir->child('cpanfile.snapshot')->slurp };
local $ENV{BEAD_COOLDOWN_NOW} = 1798049356 + 86400;

# Apache::LogFormat::Compiler builds with Module::Build::Tiny: a build-only dependency
$app->write_cpanfile("requires 'JSON::MaybeXS';\nrequires 'Apache::LogFormat::Compiler';\n");
$app->cmd($bead, "install", "--cooldown", "3d");
is $app->exit_code, 0, "install --cooldown" or diag $app->stderr;
like $snap->(), qr/^  Cpanel-JSON-XS-4\.85$/m, "the cooldown holds 4.86 back";

$app->cmd($bead, "update", "--cooldown", "3d", "--cooldown-exempt", "Cpanel::JSON::XS", "Cpanel::JSON::XS");
is $app->exit_code, 0, "update --cooldown-exempt X X" or diag $app->stderr;
like $snap->(), qr/^  Cpanel-JSON-XS-4\.86$/m, "takes the release the cooldown held back";
like $app->stdout, qr/^ \+ Cpanel-JSON-XS 4\.86$/m;

done_testing;
