# bead: a rollout that can't swap the new lib into local/ leaves the user's own files in
# local/bin where they were (they are kept across rollouts, Carton #248)
use strict;
use Test::More;
use File::Temp ();
use Path::Tiny ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

plan skip_all => "root ignores directory permissions" if $> == 0;

my $bead = Bead::Test::bead_bin();
my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name) = @_;
    my $dir = "$src/Bead-Swap$name-0.01";
    system("mkdir", "-p", "$dir/lib/Bead") == 0 or die;
    Path::Tiny->new("$dir/lib/Bead/Swap$name.pm")->spew("package Bead::Swap$name;\nour \$VERSION = '0.01';\n1;\n");
    Path::Tiny->new("$dir/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead::Swap$name', VERSION => '0.01');\n");
    system("tar", "czf", "$dir.tar.gz", "-C", $src, "Bead-Swap$name-0.01") == 0 or die;
    "$dir.tar.gz";
}
my %d = map { $_ => dist($_) } qw(Run Dev);

my $app = cli(clean => 1);
$app->write_cpanfile(<<"CF");
requires 'Bead::SwapRun', url => 'file://$d{Run}';
on develop => sub { requires 'Bead::SwapDev', url => 'file://$d{Dev}' };
CF
$app->cmd_ok($bead, "install", "--local");
my $local = $app->dir->child("local");
my $mine = $local->child("bin/mine");
$mine->parent->mkpath;
$mine->spew("#!/bin/sh\necho mine\n");

# a rollout of another set (so it isn't skipped), into a local/ whose entries can't be renamed
chmod 0555, $local or die $!;
$app->cmd($bead, "install", "--local", "--with-develop");
chmod 0755, $local or die $!;
isnt $app->exit_code, 0, "the rollout fails: local/ is read-only";
ok -e $mine, "local/bin/mine is still there after the failed rollout";
ok !-e $local->child("lib/perl5/Bead/SwapDev.pm"), "and local/ is otherwise as it was";

done_testing;
