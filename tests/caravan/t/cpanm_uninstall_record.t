# caravan: `caravan lib uninstall` takes the install record (.meta/<dist>) out too, so `caravan lib
# list` doesn't show the dist any more (cpanminus #415), and fails when a file can't be
# removed, leaving what it needs to uninstall again (cpanminus #262). From cpanminus's
# xt/uninstall_record.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $dir = $app->dir;
my $lib = "$dir/lib/lib/perl5";

$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue");
my ($meta) = glob "$lib/*/.meta/Hash-MultiValue-*";
ok $meta && -d $meta, "the install record is there";
$app->run("lib", "uninstall", "-l", "lib", "Hash::MultiValue");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Removed Hash-MultiValue-[\d.]+ /m, "uninstalled";
ok !-e $meta, "and the record is gone";
$app->run_ok("lib", "list", "-l", "lib");
unlike $app->stdout, qr/Hash::MultiValue/, "caravan lib list doesn't show it";

SKIP: {
    skip "root can remove a read-only directory's files", 8 if $> == 0;
    $app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue");
    chmod 0555, "$lib/Hash" or die $!;
    $app->run("lib", "uninstall", "-l", "lib", "Hash::MultiValue");
    chmod 0755, "$lib/Hash";
    isnt $app->exit_code, 0, "a file that couldn't be removed fails the uninstall";
    like $app->stderr, qr/MultiValue\.pm: Permission denied/, "naming the file";
    unlike $app->stderr, qr/^Removed /m, "not uninstalled";
    ok +(() = glob("$lib/*/auto/Hash/MultiValue/.packlist")), "the .packlist stays, to uninstall again";
    ok +(() = glob("$lib/*/.meta/Hash-MultiValue-*")), "and the record";
    $app->run("lib", "uninstall", "-l", "lib", "Hash::MultiValue");
    is $app->exit_code, 0, "which then works" or diag $app->stderr;
    ok !-e "$lib/Hash/MultiValue.pm", "... and removes the file";
}

done_testing;
