# bead-only: Carton #286 (`carton bundle` ignored --cpanfile) and #162 (`install --cached`
# with a custom --path looked for vendor/cache in the wrong place). PER-80.
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

subtest 'bundle --cpanfile' => sub {
    my $app = cli();
    $app->write_file('cpanfile.foo', "requires 'Try::Tiny', '== 0.12';\n");
    $app->run("install", "--cpanfile", "cpanfile.foo");
    $app->run("bundle", "--cpanfile", "cpanfile.foo");
    is $app->exit_code, 0, "bundle succeeds" or diag $app->stderr;
    ok -f ($app->dir . "/vendor/cache/authors/id/D/DO/DOY/Try-Tiny-0.12.tar.gz"), "the cpanfile.foo dist is bundled";
};

subtest 'install --cached --path elsewhere' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Try::Tiny', '== 0.12';\n");
    $app->run("install");
    $app->run("bundle");
    $app->clean_local;

    $app->run("install", "--cached", "--path", "other/local");
    is $app->exit_code, 0, "install --cached succeeds" or diag $app->stderr;
    ok -e ($app->dir . "/other/local/lib/perl5/Try/Tiny.pm"), "installed into the custom path from vendor/cache";
};

done_testing;
