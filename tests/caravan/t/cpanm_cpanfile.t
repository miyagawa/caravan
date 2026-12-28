# caravan: `caravan install` in a project installs its cpanfile's requirements, runtime and
# test, at the versions it pins; --cpanfile names another file. From cpanminus's
# xt/cpanfile.t (`cpanm --installdeps DIR`). Its --with-configure block is dropped: a
# cpanfile's configure requirements stay out of the project by design.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use Caravan::Test::Snapshot;

my $app = cli();
my $snapshot = sub { Caravan::Test::Snapshot->load($app->dir->child(@_)) };

{
    my $d = testdist($app, "cpanfile_app");
    $app->run_in_dir($d, "install");
    is $app->exit_code, 0 or diag $app->stderr;
    my %d = map { $_->name => $_ } $snapshot->("cpanfile_app/cpanfile.snapshot")->distributions;
    ok $d{"Hash-MultiValue-0.10"}, "== 0.10";
    ok $d{"Try-Tiny-0.11"}, ">= 0.07, < 0.12: the newest in the range";
    ok +(grep /^Test-Warn-/, keys %d), "the test requirement";
    ok !(grep /^Module-Build-Tiny-/, keys %d), "not the configure requirement";
    $app->run_in_dir($d, "exec", "perl", "-MHash::MultiValue", "-MTry::Tiny", "-e", 'print "$Hash::MultiValue::VERSION $Try::Tiny::VERSION"');
    is $app->stdout, "0.10 0.11", "both on \@INC";
}

{
    my $d = testdist($app, "cpanfile_bad_app");
    $app->run_in_dir($d, "install");
    isnt $app->exit_code, 0, "a cpanfile that doesn't compile";
    like $app->stderr, qr/Bareword "foobar" not allowed/;
    ok !$app->dir->child("cpanfile_bad_app/cpanfile.snapshot")->exists, "no snapshot";
}

{
    my $d = testdist($app, "cpanfile_app2");
    $app->run_in_dir($d, "install", "--cpanfile", "cpanfile.foobar");
    is $app->exit_code, 0 or diag $app->stderr;
    my %d = map { $_->name => $_ } $snapshot->("cpanfile_app2/cpanfile.foobar.snapshot")->distributions;
    ok $d{"Hash-MultiValue-0.12"}, "--cpanfile: its == 0.12";
}

{
    my $d = testdist($app, "cpanfile_non_resolvable");
    $app->run_in_dir($d, "install");
    isnt $app->exit_code, 0, "requirements that can't all be met";
    like $app->stderr, qr/no version of File::Spec satisfies every requirement/;
    like $app->stderr, qr/== 3\.33\s+the cpanfile/;
    like $app->stderr, qr/>= 3\.40\s+required by Path-Tiny-0\.068/;
}

done_testing;
