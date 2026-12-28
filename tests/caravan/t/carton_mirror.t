# caravan: a directory index before CPAN, with Carton's own mirror (PERL_CARTON_MIRROR is
# `caravan install -i DIR`). A module it lists comes from it, one it doesn't from CPAN, and a
# version it can't satisfy fails naming it (the first index that lists a module owns it,
# where Carton's cpanm --cascade-search went on to CPAN). Ported from Carton xt/cli/mirror.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Path::Tiny ();

my $mirror = Path::Tiny->new("$Caravan::Test::TESTS/carton/xt/mirror")->realpath;
ok -d $mirror, "Carton's mirror: $mirror";

my $version = sub {
    my($app, $module) = @_;
    $app->run_ok("exec", "perl", "-M$module", "-e", "print $module->VERSION");
    $app->stdout;
};

subtest 'a module the mirror lists comes from it' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Hash::MultiValue';\n");
    $app->run_ok("install", "-i", "$mirror");
    $app->run_ok("list");
    like $app->stdout, qr/^Hash::MultiValue \(0\.08\)$/m, "list: the mirror's 0.08, not CPAN's newer";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr{^  Hash-MultiValue-0\.08\n    pathname: M/MI/MIYAGAWA/Hash-MultiValue-0\.08\.tar\.gz$}m, "the snapshot pins it";
    is $version->($app, "Hash::MultiValue"), "0.08", "exec loads it";
};

subtest 'one it lacks comes from CPAN' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'PSGI';\n");
    $app->run_ok("install", "-i", "$mirror");
    like $app->dir->child('cpanfile.snapshot')->slurp, qr{^  PSGI-[\d.]+\n    pathname: \S+/PSGI-[\d.]+\.tar\.gz$}m, "the snapshot pins CPAN's PSGI";
    $app->run_ok("list");
    like $app->stdout, qr/^PSGI \(/m, "list has it";
};

# Carton passes cpanm --cascade-search, so CPAN's newer Hash::MultiValue was found; the
# main CLI keeps to the index that lists the module
subtest "a version the mirror can't satisfy fails, naming it" => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Hash::MultiValue', '0.10';\n");
    $app->run("install", "-i", "$mirror");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/^error: no release of Hash::MultiValue on the index file:\/\/\Q$mirror\E satisfies >= 0\.10 \(it has 0\.08\): that index lists Hash::MultiValue, so no later index or CPAN is asked for it$/m, "naming the index and the version it has" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

done_testing;
