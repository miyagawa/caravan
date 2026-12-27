# cpm install reads its options with Getopt::Long's bundling: a short option's value may
# follow it in the same word (-w4, -Llocal), short flags cluster (-gv), a negatable option
# takes --noX as well as --no-X, and --default-resolvers and --use-install-command are
# options. A one-letter name is a long option too (--g, --w=4), `+` stands for `--`, a
# number in a bundle ends where its digits do (-w4v), and a number is perl's (1_2, +3).
# Each form is given with an unknown option, which is then the only one refused,
# so nothing is installed.
use v5.24;
use warnings;
use Capture::Tiny 'capture';
use File::Temp 'tempdir';
use Test::More;
use Bead::Test;

my $home = tempdir CLEANUP => 1;

for my $form (qw(-w4 -gv -Llocal --notest --nocolor --default-resolvers --no-default-resolvers --use-install-command --g --w=4 -w4v --workers=1_2 --workers=+3 +verbose)) {
    my @cmd = Bead::Test::tool_cmd('cpm');
    my ($out, $err, $status) = capture {
        local %ENV = %ENV;
        delete $ENV{$_} for grep /^PERL_CPM_/, keys %ENV;
        $ENV{PERL5LIB} = Bead::Test::clean_perl5lib();
        $ENV{BEAD_HOME} = $home;
        chdir $home or die;
        system @cmd, "install", "--home", $home, $form, "--bogus-option", "Foo";
    };
    my @unknown = $err =~ /^Unknown option: (.*)$/mg;
    is_deeply \@unknown, ["bogus-option"], "$form is an option cpm takes" or diag $err;
}

done_testing;
