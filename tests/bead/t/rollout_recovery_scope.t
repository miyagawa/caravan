# bead: what a rollout clears next to local/ is only what a rollout made there: a
# .local.tmp-<pid> or .local.old-<pid> directory holding its mark. A directory of the
# user's with such a name, one without the mark, and a link are left alone and never
# restored from. Old entries that can't be put back stay where they are, and say so.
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
    my $dir = "$src/Bead-Scope$name-0.01";
    system("mkdir", "-p", "$dir/lib/Bead") == 0 or die;
    Path::Tiny->new("$dir/lib/Bead/Scope$name.pm")->spew("package Bead::Scope$name;\nour \$VERSION = '0.01';\n1;\n");
    Path::Tiny->new("$dir/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead::Scope$name', VERSION => '0.01');\n");
    system("tar", "czf", "$dir.tar.gz", "-C", $src, "Bead-Scope$name-0.01") == 0 or die;
    "$dir.tar.gz";
}
my %d = map { $_ => dist($_) } qw(Run Dev);

my $app = cli(clean => 1);
$app->write_cpanfile(<<"CF");
requires 'Bead::ScopeRun', url => 'file://$d{Run}';
on develop => sub { requires 'Bead::ScopeDev', url => 'file://$d{Dev}' };
CF
$app->cmd_ok($bead, "install", "--local");
my $dir = $app->dir;
my $local = $dir->child("local");
$local->child("bin")->mkpath;
$local->child("bin/mine")->spew("mine\n");

my $elsewhere = Path::Tiny->tempdir;
$elsewhere->child(".bead-rollout-scratch")->spew("old");
$elsewhere->child("bin")->mkpath;
$elsewhere->child("bin/linked")->spew("x\n");
my %theirs = (
    ".local.old-backup/bin/theirs" => "a name with no process id",
    ".local.tmp-notes/todo.txt"    => "the same for .tmp-",
    ".local.old-123/bin/unmarked"  => "a process id but no mark",
    ".local.tmp-124/lib/unmarked"  => "the same for .tmp-",
);
for my $f (sort keys %theirs) {
    $dir->child($f)->parent->mkpath;
    $dir->child($f)->spew("theirs\n");
}
symlink $elsewhere, $dir->child(".local.old-125") or die $!;
# a rollout killed before it marked its directory: empty, with a rollout's name
$dir->child(".local.tmp-126")->mkpath;
# or between making its mark and writing it: nothing but an empty mark
$dir->child(".local.$_")->mkpath, $dir->child(".local.$_/.bead-rollout-scratch")->spew("") for qw(tmp-127 old-128);
# an empty mark beside files isn't a rollout's doing
$dir->child(".local.tmp-129/lib")->mkpath;
$dir->child(".local.tmp-129/.bead-rollout-scratch")->spew("");

# what a swap that was killed leaves: the old entries, marked
my $old = $dir->child(".local.old-999");
$old->child("bin")->mkpath;
$old->child(".bead-rollout-scratch")->spew("old");
$old->child("bin/restored")->spew("restored\n");

chmod 0555, $local or die $!;
$app->cmd($bead, "install", "--local", "--with-develop");
chmod 0755, $local or die $!;
isnt $app->exit_code, 0, "the old entries can't be put back: local/ is read-only";
like $app->stderr, qr/can't put back what an interrupted install moved out of .*local/i, "which the error says";
like $app->stderr, qr/\.local\.old-999/, "naming where they are";
ok -e $old->child("bin/restored"), "and they are still there";

$app->cmd_ok($bead, "install", "--local", "--with-develop");
ok -e $local->child("lib/perl5/Bead/ScopeDev.pm"), "the rollout is done";
ok -e $local->child("bin/restored"), "the old entries went back first";
ok !-e $old, "and their directory is gone";
ok -e $dir->child($_), "$theirs{$_}: left alone" for sort keys %theirs;
ok -l $dir->child(".local.old-125"), "a link is left alone";
ok !-e $dir->child(".local.tmp-126"), "an empty directory with a rollout's name is removed";
ok !-e $dir->child(".local.$_"), "so is one holding only an empty mark ($_)" for qw(tmp-127 old-128);
ok -e $dir->child(".local.tmp-129/lib"), "one with an empty mark and something else is left alone";
ok !-e $local->child("bin/$_"), "nothing restored from them ($_)" for qw(theirs unmarked linked);
ok -e $elsewhere->child("bin/linked"), "and the link's directory is untouched";

done_testing;
