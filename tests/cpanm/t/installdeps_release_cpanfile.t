use strict;
use Test::More;
use Bead::Test::Cpanm;
use File::Temp qw(tempdir);

# a release's shipped cpanfile isn't what --installdeps/--showdeps read: its Makefile.PL
# is (cpanminus #300). A directory's cpanfile is the project's, and is.
my $tmp = tempdir(CLEANUP => 1);
system("tar", "-czf", "$tmp/Ships-Cpanfile-0.01.tar.gz", "-C", "testdist", "Ships-Cpanfile-0.01") == 0 or die "tar failed";

my $out = run "--showdeps", "$tmp/Ships-Cpanfile-0.01.tar.gz";
like $out, qr/^Hash::MultiValue$/m, "a tarball: its Makefile.PL's prereqs";
unlike $out, qr/Acme::FromCpanfileOnly/, "not its cpanfile's";

$out = run "--showdeps", "./testdist/Ships-Cpanfile-0.01";
like $out, qr/^Acme::FromCpanfileOnly$/m, "a directory: its cpanfile";

done_testing;
